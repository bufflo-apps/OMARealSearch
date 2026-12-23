//! OMA Real Search core: file-name index + source content search.
//!
//! v5 memory redesign. Bufflo's PC kernel OOM-killed v4 at ~9.5 GB anon RSS.
//! Causes in v4: every entry owned four heap Strings (name/path/dir/lower),
//! and the Tauri layer deep-cloned the whole index for every search.
//! v5 stores all paths once in a single byte arena plus one fixed-size
//! record per entry (no name/dir/lowercase duplicates), enforces a hard
//! memory/entry cap while building, and the app shares the index via Arc.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub const DEFAULT_MEMORY_LIMIT_MB: u64 = 1024;
pub const DEFAULT_MAX_ENTRIES: usize = 2_000_000;
pub const DEFAULT_MAX_CONTENT_FILE_KB: u64 = 1024;

pub const DEFAULT_EXCLUDES: &[&str] = &[
    "node_modules",
    "target",
    ".git",
    ".cache",
    ".cargo",
    ".rustup",
    ".local",
    "proc",
    "sys",
    "dev",
    "run",
    "snap",
    ".Trash",
    ".Trash-1000",
    "lost+found",
    "__pycache__",
    ".venv",
    "venv",
    "dist",
    "build",
    ".next",
    ".svn",
    ".hg",
    ".mozilla",
    ".var",
    ".npm",
    ".yarn",
    ".pnpm-store",
    ".gradle",
    ".m2",
    ".nuget",
    ".wine",
    ".steam",
    ".snapshots",
    "timeshift",
];

/// Absolute prefixes never descended into, whatever the roots/excludes say.
const SYSTEM_PREFIXES: &[&str] = &[
    "/proc",
    "/sys",
    "/dev",
    "/run",
    "/snap",
    "/var/lib/snapd",
    "/lost+found",
];

pub const SOURCE_EXTS: &[&str] = &[
    "rs", "js", "ts", "tsx", "jsx", "py", "go", "java", "c", "h", "cpp", "hpp", "cs", "rb", "php",
    "html", "css", "scss", "md", "txt", "json", "toml", "yaml", "yml", "sh", "sql", "kt", "swift",
    "lua", "pl", "xml", "ini", "cfg",
];

/// One result row handed to the UI. Allocated only for shown rows (<= limit),
/// never for the whole index.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub dir: String,
    pub size: u64,
    pub modified: i64,
    pub is_dir: bool,
}

/// Fixed-size index record: the path lives once in `Index::paths`.
/// name/dir are slices of that path, so they cost nothing extra.
#[derive(Clone, Copy, Debug)]
struct Record {
    off: u32,
    len: u32,
    name_rel: u32,
    modified: i32,
    size: u64,
    is_dir: bool,
}

#[derive(Clone, Copy, Debug)]
struct DirRecord {
    off: u32,
    len: u32,
    mtime: i64,
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub memory_bytes: u64,
    pub max_entries: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            memory_bytes: DEFAULT_MEMORY_LIMIT_MB * 1024 * 1024,
            max_entries: DEFAULT_MAX_ENTRIES,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Index {
    records: Vec<Record>,
    paths: Vec<u8>,
    dir_records: Vec<DirRecord>,
    dir_paths: Vec<u8>,
    pub built_at: i64,
    pub roots: Vec<String>,
    pub skipped_dirs: u64,
    /// True when building stopped early at the memory/entry cap. The index
    /// is partial and the UI must warn instead of pretending it is complete.
    pub truncated: bool,
    pub limit_reason: Option<String>,
}

impl Index {
    pub fn len(&self) -> usize {
        self.records.len()
    }
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }
    pub fn path(&self, i: usize) -> &str {
        let r = &self.records[i];
        // Paths enter the arena as &str, so this is always valid UTF-8.
        std::str::from_utf8(&self.paths[r.off as usize..(r.off + r.len) as usize]).unwrap_or("")
    }
    pub fn name(&self, i: usize) -> &str {
        let r = &self.records[i];
        let start = (r.off + r.name_rel) as usize;
        std::str::from_utf8(&self.paths[start..(r.off + r.len) as usize]).unwrap_or("")
    }
    pub fn dir(&self, i: usize) -> &str {
        let r = &self.records[i];
        let end = if r.name_rel == 0 {
            r.off as usize
        } else {
            (r.off + r.name_rel - 1) as usize
        };
        std::str::from_utf8(&self.paths[r.off as usize..end]).unwrap_or("")
    }
    pub fn entry(&self, i: usize) -> Entry {
        let r = &self.records[i];
        Entry {
            name: self.name(i).to_string(),
            path: self.path(i).to_string(),
            dir: self.dir(i).to_string(),
            size: r.size,
            modified: r.modified as i64,
            is_dir: r.is_dir,
        }
    }
    /// Resident size of the index structures themselves (arena capacities +
    /// fixed records). This is what the memory cap is enforced against.
    pub fn approx_memory_bytes(&self) -> u64 {
        (self.paths.capacity()
            + self.records.capacity() * std::mem::size_of::<Record>()
            + self.dir_paths.capacity()
            + self.dir_records.capacity() * std::mem::size_of::<DirRecord>()
            + self.roots.iter().map(|r| r.len() + 32).sum::<usize>()) as u64
    }
    fn dir_mtime(&self, dir: &str) -> Option<i64> {
        let blob = &self.dir_paths;
        self.dir_records
            .binary_search_by(|d| {
                let s = std::str::from_utf8(&blob[d.off as usize..(d.off + d.len) as usize])
                    .unwrap_or("");
                s.cmp(dir)
            })
            .ok()
            .map(|i| self.dir_records[i].mtime)
    }
}

/// Builds an Index under a hard cap. `push` returns false once the cap is
/// hit; callers must stop walking instead of pushing on into OOM.
pub struct IndexBuilder {
    idx: Index,
    limits: Limits,
}

impl IndexBuilder {
    pub fn new(limits: Limits) -> Self {
        IndexBuilder {
            idx: Index::default(),
            limits,
        }
    }
    pub fn with_roots(mut self, roots: &[String]) -> Self {
        self.idx.roots = roots.to_vec();
        self.idx.built_at = now_secs();
        self
    }
    /// Pre-size arenas (refresh path) so growth never copies a huge blob.
    pub fn reserve(&mut self, path_bytes: usize, entries: usize) {
        let cap = self.limits.memory_bytes as usize;
        self.idx.paths.reserve(path_bytes.min(cap));
        self.idx
            .records
            .reserve(entries.min(self.limits.max_entries));
    }
    pub fn len(&self) -> usize {
        self.idx.records.len()
    }
    pub fn is_empty(&self) -> bool {
        self.idx.records.is_empty()
    }
    pub fn truncated(&self) -> bool {
        self.idx.truncated
    }
    fn projected_bytes(&self, extra_path: usize, extra_dir_path: usize) -> u64 {
        // Used bytes (not capacity) plus 25% headroom for allocator/growth,
        // so the cap trips before resident memory actually reaches it.
        let used = self.idx.paths.len()
            + extra_path
            + (self.idx.records.len() + 1) * std::mem::size_of::<Record>()
            + self.idx.dir_paths.len()
            + extra_dir_path
            + (self.idx.dir_records.len() + 1) * std::mem::size_of::<DirRecord>();
        (used as u64).saturating_mul(5) / 4 + 64 * 1024
    }
    fn trip(&mut self, reason: String) -> bool {
        self.idx.truncated = true;
        if self.idx.limit_reason.is_none() {
            self.idx.limit_reason = Some(reason);
        }
        false
    }
    pub fn push(&mut self, path: &str, size: u64, modified: i64, is_dir: bool) -> bool {
        if self.idx.truncated {
            return false;
        }
        if self.idx.records.len() >= self.limits.max_entries {
            return self.trip(format!(
                "entry cap reached ({} entries); index is partial — narrow the roots or raise the cap in Settings",
                self.limits.max_entries
            ));
        }
        if self.projected_bytes(path.len(), 0) > self.limits.memory_bytes {
            return self.trip(format!(
                "memory cap reached ({} MB) at {} entries; index is partial — narrow the roots, add excludes, or raise the cap in Settings",
                self.limits.memory_bytes / 1048576,
                self.idx.records.len()
            ));
        }
        let off = match u32::try_from(self.idx.paths.len()) {
            Ok(v) => v,
            Err(_) => return self.trip("path arena exceeds 4 GB; index is partial".into()),
        };
        let name_rel = path.rfind('/').map(|i| i as u32 + 1).unwrap_or(0);
        self.idx.paths.extend_from_slice(path.as_bytes());
        self.idx.records.push(Record {
            off,
            len: path.len() as u32,
            name_rel,
            modified: modified.clamp(0, i32::MAX as i64) as i32,
            size: if is_dir { 0 } else { size },
            is_dir,
        });
        true
    }
    pub fn push_entry(&mut self, e: &Entry) -> bool {
        self.push(&e.path, e.size, e.modified, e.is_dir)
    }
    pub fn set_dir_mtime(&mut self, dir: &str, mtime: i64) {
        if self.idx.truncated {
            return;
        }
        if self.projected_bytes(0, dir.len()) > self.limits.memory_bytes {
            self.trip(format!(
                "memory cap reached ({} MB); index is partial",
                self.limits.memory_bytes / 1048576
            ));
            return;
        }
        if let Ok(off) = u32::try_from(self.idx.dir_paths.len()) {
            self.idx.dir_paths.extend_from_slice(dir.as_bytes());
            self.idx.dir_records.push(DirRecord {
                off,
                len: dir.len() as u32,
                mtime,
            });
        }
    }
    pub fn finish(mut self) -> Index {
        // Sort dir mtimes for binary search; dedup keeps the last write.
        let blob = &self.idx.dir_paths;
        self.idx.dir_records.sort_by(|a, b| {
            let sa = &blob[a.off as usize..(a.off + a.len) as usize];
            let sb = &blob[b.off as usize..(b.off + b.len) as usize];
            sa.cmp(sb)
        });
        let blob = &self.idx.dir_paths;
        self.idx.dir_records.dedup_by(|a, b| {
            blob[a.off as usize..(a.off + a.len) as usize]
                == blob[b.off as usize..(b.off + b.len) as usize]
        });
        self.idx.paths.shrink_to_fit();
        self.idx.records.shrink_to_fit();
        self.idx.dir_paths.shrink_to_fit();
        self.idx.dir_records.shrink_to_fit();
        self.idx
    }
}

fn default_memory_limit_mb() -> u64 {
    DEFAULT_MEMORY_LIMIT_MB
}
fn default_max_entries() -> usize {
    DEFAULT_MAX_ENTRIES
}
fn default_max_content_file_kb() -> u64 {
    DEFAULT_MAX_CONTENT_FILE_KB
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Settings {
    pub roots: Vec<String>,
    pub excludes: Vec<String>,
    pub auto_refresh: bool,
    pub refresh_minutes: u32,
    pub lang: String,
    pub theme: String,
    #[serde(default = "default_memory_limit_mb")]
    pub memory_limit_mb: u64,
    #[serde(default = "default_max_entries")]
    pub max_entries: usize,
    #[serde(default = "default_max_content_file_kb")]
    pub max_content_file_kb: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            roots: default_roots(),
            excludes: DEFAULT_EXCLUDES.iter().map(|s| s.to_string()).collect(),
            auto_refresh: false,
            refresh_minutes: 30,
            lang: "en".into(),
            theme: "caramel".into(),
            memory_limit_mb: DEFAULT_MEMORY_LIMIT_MB,
            max_entries: DEFAULT_MAX_ENTRIES,
            max_content_file_kb: DEFAULT_MAX_CONTENT_FILE_KB,
        }
    }
}

impl Settings {
    pub fn limits(&self) -> Limits {
        Limits {
            memory_bytes: self.memory_limit_mb.clamp(64, 16384) * 1024 * 1024,
            max_entries: self.max_entries.clamp(10_000, 20_000_000),
        }
    }
    pub fn content_limit_bytes(&self) -> u64 {
        self.max_content_file_kb.clamp(16, 16384) * 1024
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ContentHit {
    pub path: String,
    pub line: u64,
    pub text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SearchResult<T> {
    pub items: Vec<T>,
    pub total: usize,
    pub elapsed_ms: u64,
    pub truncated: bool,
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"))
}

pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".local/share"));
    base.join("omarealsearch")
}

pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Actual resident set size of this process (Linux /proc), 0 if unknown.
/// Shown in the UI next to the index estimate so the cap is honest.
pub fn process_rss_bytes() -> u64 {
    if let Ok(text) = std::fs::read_to_string("/proc/self/status") {
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:") {
                if let Some(kb) = rest
                    .split_whitespace()
                    .next()
                    .and_then(|v| v.parse::<u64>().ok())
                {
                    return kb * 1024;
                }
            }
        }
    }
    0
}

/// Home + mounted drives under /mnt and /media (from /proc/mounts).
pub fn default_roots() -> Vec<String> {
    let mut roots = vec![home_dir().to_string_lossy().into_owned()];
    if let Ok(mounts) = std::fs::read_to_string("/proc/mounts") {
        for line in mounts.lines() {
            let mut it = line.split_whitespace();
            let _dev = it.next();
            if let Some(mp) = it.next() {
                let mp = mp.replace("\\040", " ");
                if (mp.starts_with("/mnt/") || mp.starts_with("/media/")) && !roots.contains(&mp) {
                    roots.push(mp);
                }
            }
        }
    }
    normalize_roots(&roots)
}

fn is_system_path(p: &Path) -> bool {
    SYSTEM_PREFIXES.iter().any(|pre| p.starts_with(pre))
}

/// Drop duplicate roots and roots already covered by a parent root
/// (indexing /home/z and /home/z/data twice doubles memory for nothing),
/// and drop system roots outright.
pub fn normalize_roots(roots: &[String]) -> Vec<String> {
    let mut paths: Vec<PathBuf> = roots
        .iter()
        .map(|r| PathBuf::from(r.trim()))
        .filter(|p| !p.as_os_str().is_empty() && !is_system_path(p))
        .collect();
    paths.sort_by_key(|p| p.components().count());
    let mut kept: Vec<PathBuf> = Vec::new();
    for p in paths {
        if kept.iter().any(|k| p.starts_with(k)) {
            continue;
        }
        kept.push(p);
    }
    kept.iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect()
}

fn mount_points() -> HashSet<PathBuf> {
    let mut set = HashSet::new();
    if let Ok(mounts) = std::fs::read_to_string("/proc/mounts") {
        for line in mounts.lines() {
            let mut it = line.split_whitespace();
            let _dev = it.next();
            if let Some(mp) = it.next() {
                let mp = mp.replace("\\040", " ");
                if mp != "/" {
                    set.insert(PathBuf::from(mp));
                }
            }
        }
    }
    set
}

fn excluded(name: &str, excludes: &HashSet<String>) -> bool {
    excludes.contains(name)
}

struct WalkCtx {
    excludes: HashSet<String>,
    mounts: HashSet<PathBuf>,
    roots: HashSet<PathBuf>,
}

impl WalkCtx {
    fn new(roots: &[String], excludes: &[String]) -> Self {
        WalkCtx {
            excludes: excludes.iter().cloned().collect(),
            mounts: mount_points(),
            roots: roots.iter().map(PathBuf::from).collect(),
        }
    }
    /// Descend into `dir`? Excluded names, system prefixes, and nested
    /// mount points (already covered by their own root, or foreign
    /// filesystems) are listed as entries but never walked.
    fn descend(&self, dir: &Path, name: &str) -> bool {
        !excluded(name, &self.excludes)
            && !is_system_path(dir)
            && (self.roots.contains(dir) || !self.mounts.contains(dir))
    }
}

fn entry_meta(ent: &std::fs::DirEntry) -> (u64, i64) {
    let meta = ent.metadata().ok();
    let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
    let modified = meta
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    (size, modified)
}

fn dir_mtime_secs(dir: &Path) -> i64 {
    std::fs::metadata(dir)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Walk roots and build the name index under `limits`. Symlinked dirs are
/// not followed; unreadable dirs are counted as skipped, never fatal.
/// Stops at the cap and returns a partial, `truncated` index.
pub fn build_index_limited(roots: &[String], excludes: &[String], limits: Limits) -> Index {
    let roots = normalize_roots(roots);
    let ctx = WalkCtx::new(&roots, excludes);
    let mut b = IndexBuilder::new(limits).with_roots(&roots);
    let mut skipped = 0u64;
    'outer: for root in &roots {
        let rp = PathBuf::from(root);
        if !rp.is_dir() {
            continue;
        }
        let mut stack: Vec<PathBuf> = vec![rp];
        while let Some(dir) = stack.pop() {
            if b.truncated() {
                break 'outer;
            }
            b.set_dir_mtime(&dir.to_string_lossy(), dir_mtime_secs(&dir));
            let rd = match std::fs::read_dir(&dir) {
                Ok(r) => r,
                Err(_) => {
                    skipped += 1;
                    continue;
                }
            };
            for ent in rd.flatten() {
                let Ok(ft) = ent.file_type() else { continue };
                let name = ent.file_name().to_string_lossy().into_owned();
                let path = ent.path();
                let (size, modified) = entry_meta(&ent);
                if !b.push(&path.to_string_lossy(), size, modified, ft.is_dir()) {
                    break 'outer;
                }
                if ft.is_dir() && ctx.descend(&path, &name) {
                    stack.push(path);
                }
            }
        }
    }
    let mut idx = b.finish();
    idx.skipped_dirs = skipped;
    idx
}

pub fn build_index(roots: &[String], excludes: &[String]) -> Index {
    build_index_limited(roots, excludes, Limits::default())
}

// ---- Binary index file (ORS5; reads ORS3 from v3/v4) ----
// Streamed both ways: the whole file is never held in memory next to the
// index it is building (that doubling was part of the v4 peak).
fn write_varint<W: Write>(w: &mut W, mut v: u64) -> std::io::Result<()> {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            return w.write_all(&[b]);
        }
        w.write_all(&[b | 0x80])?;
    }
}
fn read_varint<R: Read>(r: &mut R) -> Option<u64> {
    let (mut v, mut shift) = (0u64, 0u32);
    loop {
        let mut buf = [0u8; 1];
        r.read_exact(&mut buf).ok()?;
        let b = buf[0];
        v |= ((b & 0x7f) as u64) << shift;
        if b & 0x80 == 0 {
            return Some(v);
        }
        shift += 7;
        if shift > 63 {
            return None;
        }
    }
}
fn write_str<W: Write>(w: &mut W, s: &str) -> std::io::Result<()> {
    write_varint(w, s.len() as u64)?;
    w.write_all(s.as_bytes())
}
fn read_str_into<R: Read>(r: &mut R, buf: &mut Vec<u8>) -> Option<()> {
    let n = read_varint(r)? as usize;
    if n > 1_000_000 {
        return None;
    }
    buf.clear();
    buf.resize(n, 0);
    r.read_exact(buf).ok()?;
    Some(())
}

pub fn write_index<W: Write>(idx: &Index, w: &mut W) -> std::io::Result<()> {
    w.write_all(b"ORS5")?;
    write_varint(w, idx.built_at as u64)?;
    write_varint(w, idx.skipped_dirs)?;
    w.write_all(&[idx.truncated as u8])?;
    write_str(w, idx.limit_reason.as_deref().unwrap_or(""))?;
    write_varint(w, idx.roots.len() as u64)?;
    for r in &idx.roots {
        write_str(w, r)?;
    }
    write_varint(w, idx.dir_records.len() as u64)?;
    for d in &idx.dir_records {
        let s = std::str::from_utf8(&idx.dir_paths[d.off as usize..(d.off + d.len) as usize])
            .unwrap_or("");
        write_str(w, s)?;
        write_varint(w, d.mtime as u64)?;
    }
    write_varint(w, idx.records.len() as u64)?;
    for (i, r) in idx.records.iter().enumerate() {
        write_str(w, idx.path(i))?;
        write_varint(w, r.size)?;
        write_varint(w, r.modified as u64)?;
        w.write_all(&[r.is_dir as u8])?;
    }
    Ok(())
}

pub fn read_index<R: Read>(r: &mut R, limits: Limits) -> Option<Index> {
    let mut magic = [0u8; 4];
    r.read_exact(&mut magic).ok()?;
    let v5 = match &magic {
        b"ORS5" => true,
        b"ORS3" => false,
        _ => return None,
    };
    let built_at = read_varint(r)? as i64;
    let skipped_dirs = read_varint(r)?;
    let (mut truncated, mut limit_reason) = (false, None);
    let mut buf: Vec<u8> = Vec::new();
    if v5 {
        let mut flag = [0u8; 1];
        r.read_exact(&mut flag).ok()?;
        truncated = flag[0] != 0;
        read_str_into(r, &mut buf)?;
        let reason = String::from_utf8_lossy(&buf).into_owned();
        if !reason.is_empty() {
            limit_reason = Some(reason);
        }
    }
    let nroots = read_varint(r)? as usize;
    if nroots > 10_000 {
        return None;
    }
    let mut roots = Vec::with_capacity(nroots);
    for _ in 0..nroots {
        read_str_into(r, &mut buf)?;
        roots.push(String::from_utf8_lossy(&buf).into_owned());
    }
    let mut b = IndexBuilder::new(limits).with_roots(&roots);
    b.idx.built_at = built_at;
    let ndirs = read_varint(r)? as usize;
    for _ in 0..ndirs {
        read_str_into(r, &mut buf)?;
        let m = read_varint(r)? as i64;
        if !b.truncated() {
            // Copy out of the reusable buffer before the next read.
            let dir = String::from_utf8_lossy(&buf).into_owned();
            b.set_dir_mtime(&dir, m);
        }
    }
    let n = read_varint(r)? as usize;
    for _ in 0..n {
        read_str_into(r, &mut buf)?;
        let size = read_varint(r)?;
        let modified = read_varint(r)? as i64;
        let mut flag = [0u8; 1];
        r.read_exact(&mut flag).ok()?;
        if !b.truncated() {
            let path = String::from_utf8_lossy(&buf).into_owned();
            b.push(&path, size, modified, flag[0] != 0);
        }
        // Past the cap we keep draining the stream cheaply without storing,
        // so a too-big old index loads as a partial index, not an OOM.
    }
    let mut idx = b.finish();
    idx.skipped_dirs = skipped_dirs;
    if truncated && !idx.truncated {
        idx.truncated = true;
        idx.limit_reason = limit_reason;
    }
    Some(idx)
}

pub fn index_to_bytes(idx: &Index) -> Vec<u8> {
    let mut out = Vec::new();
    let _ = write_index(idx, &mut out);
    out
}
pub fn index_from_bytes(data: &[u8]) -> Option<Index> {
    read_index(&mut std::io::Cursor::new(data), Limits::default())
}
pub fn index_from_bytes_limited(data: &[u8], limits: Limits) -> Option<Index> {
    read_index(&mut std::io::Cursor::new(data), limits)
}

pub fn save_index(idx: &Index) -> Result<String, String> {
    let dir = data_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join("index.bin");
    let tmp = dir.join("index.bin.tmp");
    {
        let f = std::fs::File::create(&tmp).map_err(|e| e.to_string())?;
        let mut w = BufWriter::with_capacity(1 << 20, f);
        write_index(idx, &mut w).map_err(|e| e.to_string())?;
        w.flush().map_err(|e| e.to_string())?;
    }
    std::fs::rename(&tmp, &file).map_err(|e| e.to_string())?;
    Ok(file.to_string_lossy().into_owned())
}

#[derive(Deserialize)]
struct LegacyIndex {
    entries: Vec<Entry>,
    #[serde(default)]
    built_at: i64,
    #[serde(default)]
    roots: Vec<String>,
    #[serde(default)]
    skipped_dirs: u64,
}

pub fn load_index_limited(limits: Limits) -> Option<Index> {
    if let Ok(f) = std::fs::File::open(data_dir().join("index.bin")) {
        let mut r = BufReader::with_capacity(1 << 20, f);
        if let Some(idx) = read_index(&mut r, limits) {
            return Some(idx);
        }
    }
    // Legacy JSON index: only if it is not huge (parsing a giant JSON index
    // is itself a memory spike; past the cap, rebuild instead).
    let json_path = data_dir().join("index.json");
    let meta = std::fs::metadata(&json_path).ok()?;
    if meta.len() > 256 * 1024 * 1024 {
        return None;
    }
    let f = std::fs::File::open(&json_path).ok()?;
    let legacy: LegacyIndex = serde_json::from_reader(BufReader::new(f)).ok()?;
    let mut b = IndexBuilder::new(limits).with_roots(&legacy.roots);
    b.idx.built_at = legacy.built_at;
    for e in &legacy.entries {
        if !b.push_entry(e) {
            break;
        }
    }
    let mut idx = b.finish();
    idx.skipped_dirs = legacy.skipped_dirs;
    Some(idx)
}

pub fn load_index() -> Option<Index> {
    load_index_limited(Limits::default())
}

pub fn load_settings() -> Settings {
    let file = data_dir().join("settings.json");
    if let Ok(text) = std::fs::read_to_string(&file) {
        if let Ok(s) = serde_json::from_str::<Settings>(&text) {
            return s;
        }
    }
    Settings::default()
}

pub fn save_settings(s: &Settings) -> Result<(), String> {
    let dir = data_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let text = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("settings.json"), text).map_err(|e| e.to_string())
}

// ---- Case-insensitive matching without allocation ----
// v4 cached a lowercase copy of every path; that duplicate is gone.
// ASCII (the vast majority of paths) matches on bytes; non-ASCII falls
// back to a temporary lowercase of that one string only.
fn contains_ci(hay: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return true;
    }
    if hay.is_ascii() && needle_lower.is_ascii() {
        // Fast path: most paths are already lowercase, and str::contains
        // is a tuned memmem. Only fall back to case-insensitive scanning.
        if hay.contains(needle_lower) {
            return true;
        }
        let (h, n) = (hay.as_bytes(), needle_lower.as_bytes());
        if n.len() > h.len() {
            return false;
        }
        let first = n[0];
        return h[..=h.len() - n.len()].iter().enumerate().any(|(i, b)| {
            b.eq_ignore_ascii_case(&first) && h[i..i + n.len()].eq_ignore_ascii_case(n)
        });
    }
    hay.to_lowercase().contains(needle_lower)
}

fn cmp_ci(a: &str, b: &str) -> std::cmp::Ordering {
    if a.is_ascii() && b.is_ascii() {
        let (a, b) = (a.as_bytes(), b.as_bytes());
        for i in 0..a.len().min(b.len()) {
            let c = a[i].to_ascii_lowercase().cmp(&b[i].to_ascii_lowercase());
            if c != std::cmp::Ordering::Equal {
                return c;
            }
        }
        return a.len().cmp(&b.len());
    }
    a.chars()
        .flat_map(|c| c.to_lowercase())
        .cmp(b.chars().flat_map(|c| c.to_lowercase()))
}

/// Everything-style name search: whitespace tokens are AND-matched against
/// the path (which includes the name), case-insensitively. `ext:rs` filters
/// extension, `dir:` keeps folders only. Match positions are u32, and only
/// the shown rows are materialized as Entry.
pub fn search_name(
    idx: &Index,
    query: &str,
    sort: &str,
    desc: bool,
    limit: usize,
) -> SearchResult<Entry> {
    let start = Instant::now();
    let q = query.trim().to_lowercase();
    let mut ext_filter: Option<String> = None;
    let mut dir_only = false;
    let mut tokens: Vec<String> = Vec::new();
    for t in q.split_whitespace() {
        if let Some(e) = t.strip_prefix("ext:") {
            ext_filter = Some(e.trim_start_matches('.').to_string());
        } else if t == "dir:" || t == "folder:" {
            dir_only = true;
        } else {
            tokens.push(t.to_string());
        }
    }
    let matches = |i: usize| -> bool {
        let r = &idx.records[i];
        if dir_only && !r.is_dir {
            return false;
        }
        if let Some(ext) = &ext_filter {
            let name = idx.name(i);
            let ok = name.contains('.')
                && name
                    .rsplit('.')
                    .next()
                    .map(|x| x.eq_ignore_ascii_case(ext))
                    .unwrap_or(false);
            if !ok {
                return false;
            }
        }
        let path = idx.path(i);
        tokens.iter().all(|t| contains_ci(path, t))
    };
    let n = idx.records.len();
    let threads = std::thread::available_parallelism()
        .map(|v| v.get())
        .unwrap_or(4)
        .min(8);
    let mut hits: Vec<u32> = if n < 20_000 || threads <= 1 {
        (0..n).filter(|&i| matches(i)).map(|i| i as u32).collect()
    } else {
        let chunk = n.div_ceil(threads);
        std::thread::scope(|sc| {
            let handles: Vec<_> = (0..threads)
                .map(|ci| {
                    let matches = &matches;
                    sc.spawn(move || {
                        let lo = ci * chunk;
                        let hi = ((ci + 1) * chunk).min(n);
                        (lo..hi)
                            .filter(|&i| matches(i))
                            .map(|i| i as u32)
                            .collect::<Vec<u32>>()
                    })
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().unwrap_or_default())
                .collect()
        })
    };
    let total = hits.len();
    let cmp = |a: &u32, b: &u32| {
        let (ia, ib) = (*a as usize, *b as usize);
        let c = match sort {
            "size" => idx.records[ia].size.cmp(&idx.records[ib].size),
            "date" => idx.records[ia].modified.cmp(&idx.records[ib].modified),
            "path" => cmp_ci(idx.path(ia), idx.path(ib)),
            _ => {
                cmp_ci(idx.name(ia), idx.name(ib)).then_with(|| cmp_ci(idx.path(ia), idx.path(ib)))
            }
        };
        if desc {
            c.reverse()
        } else {
            c
        }
    };
    if hits.len() > limit && limit > 0 {
        hits.select_nth_unstable_by(limit - 1, cmp);
        hits.truncate(limit);
    }
    hits.sort_by(cmp);
    SearchResult {
        truncated: total > hits.len(),
        items: hits.into_iter().map(|i| idx.entry(i as usize)).collect(),
        total,
        elapsed_ms: start.elapsed().as_millis() as u64,
    }
}

fn ext_of_name(name: &str) -> &str {
    match name.rfind('.') {
        Some(i) if i + 1 < name.len() => &name[i + 1..],
        _ => "",
    }
}

/// Content search over already-indexed files, streamed line by line with a
/// reusable buffer (v4 read each whole file and lowercased every line).
/// Files over `max_file_bytes` are skipped, scanning stops once `limit`
/// hits are found, and per-file hits are capped so one file cannot flood
/// the result set.
pub fn search_content_indexed_limited(
    idx: &Index,
    query: &str,
    exts: &[String],
    case_sensitive: bool,
    use_regex: bool,
    limit: usize,
    max_file_bytes: u64,
) -> Result<SearchResult<ContentHit>, String> {
    let start = Instant::now();
    if query.is_empty() || limit == 0 {
        return Ok(SearchResult {
            items: vec![],
            total: 0,
            elapsed_ms: 0,
            truncated: false,
        });
    }
    let re = if use_regex {
        Some(
            regex::RegexBuilder::new(query)
                .case_insensitive(!case_sensitive)
                .size_limit(1 << 20)
                .build()
                .map_err(|e| format!("regex: {e}"))?,
        )
    } else {
        None
    };
    let ext_set: HashSet<String> = if exts.is_empty() {
        SOURCE_EXTS.iter().map(|s| s.to_string()).collect()
    } else {
        exts.iter()
            .map(|e| e.trim().trim_start_matches('.').to_lowercase())
            .collect()
    };
    let needle_lower = query.to_lowercase();
    let found = AtomicUsize::new(0);
    let n = idx.records.len();

    let scan_range = |lo: usize, hi: usize| -> Vec<ContentHit> {
        let mut hits: Vec<ContentHit> = Vec::new();
        let mut line_buf: Vec<u8> = Vec::with_capacity(4096);
        for i in lo..hi {
            if found.load(Ordering::Relaxed) >= limit {
                break;
            }
            let r = &idx.records[i];
            if r.is_dir || r.size > max_file_bytes {
                continue;
            }
            if !ext_set.contains(&ext_of_name(idx.name(i)).to_lowercase()) {
                continue;
            }
            let path = idx.path(i);
            let Ok(file) = std::fs::File::open(path) else {
                continue;
            };
            // Re-check the real size: the index may be stale.
            if file.metadata().map(|m| m.len()).unwrap_or(u64::MAX) > max_file_bytes {
                continue;
            }
            let mut reader = BufReader::with_capacity(64 * 1024, file);
            if reader
                .fill_buf()
                .map(|b| b.iter().take(8192).any(|x| *x == 0))
                .unwrap_or(true)
            {
                continue; // binary or unreadable
            }
            let mut lineno = 0u64;
            let mut file_hits = 0usize;
            loop {
                if found.load(Ordering::Relaxed) >= limit || file_hits >= 50 {
                    break;
                }
                line_buf.clear();
                match reader.read_until(b'\n', &mut line_buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                lineno += 1;
                let line = String::from_utf8_lossy(&line_buf);
                let hit = match &re {
                    Some(re) => re.is_match(&line),
                    None if case_sensitive => line.contains(query),
                    None => contains_ci(&line, &needle_lower),
                };
                if hit {
                    file_hits += 1;
                    found.fetch_add(1, Ordering::Relaxed);
                    let mut t = line.trim().to_string();
                    if t.chars().count() > 240 {
                        t = t.chars().take(240).collect::<String>() + "…";
                    }
                    hits.push(ContentHit {
                        path: path.to_string(),
                        line: lineno,
                        text: t,
                    });
                }
            }
        }
        hits
    };

    let threads = std::thread::available_parallelism()
        .map(|v| v.get())
        .unwrap_or(4)
        .min(8);
    let mut hits: Vec<ContentHit> = if n < 2_000 || threads <= 1 {
        scan_range(0, n)
    } else {
        let chunk = n.div_ceil(threads);
        std::thread::scope(|sc| {
            let handles: Vec<_> = (0..threads)
                .map(|ci| {
                    let scan_range = &scan_range;
                    sc.spawn(move || scan_range(ci * chunk, ((ci + 1) * chunk).min(n)))
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().unwrap_or_default())
                .collect()
        })
    };
    let total_found = found.load(Ordering::Relaxed);
    hits.sort_by(|a, b| a.path.cmp(&b.path).then(a.line.cmp(&b.line)));
    let truncated = total_found >= limit || hits.len() > limit;
    hits.truncate(limit);
    Ok(SearchResult {
        // When scanning stopped early the true total is unknown; report the
        // found count as a floor and flag truncation instead of scanning on.
        total: total_found.max(hits.len()),
        truncated,
        items: hits,
        elapsed_ms: start.elapsed().as_millis() as u64,
    })
}

pub fn search_content_indexed(
    idx: &Index,
    query: &str,
    exts: &[String],
    case_sensitive: bool,
    use_regex: bool,
    limit: usize,
) -> Result<SearchResult<ContentHit>, String> {
    search_content_indexed_limited(
        idx,
        query,
        exts,
        case_sensitive,
        use_regex,
        limit,
        DEFAULT_MAX_CONTENT_FILE_KB * 1024,
    )
}

/// Grep-style content search under roots (compat: builds a capped throwaway
/// index, then uses the indexed search).
pub fn search_content(
    roots: &[String],
    query: &str,
    exts: &[String],
    case_sensitive: bool,
    use_regex: bool,
    excludes: &[String],
    limit: usize,
) -> Result<SearchResult<ContentHit>, String> {
    let idx = build_index(roots, excludes);
    search_content_indexed(&idx, query, exts, case_sensitive, use_regex, limit)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UnifiedResult {
    pub name: SearchResult<Entry>,
    pub content: SearchResult<ContentHit>,
    pub elapsed_ms: u64,
}

/// One query, both result kinds (name first in the UI).
/// mode: "all" | "name" | "source".
/// Refuses to run when the index or the process RSS is over the cap, with
/// guidance, instead of pushing the machine into OOM.
#[allow(clippy::too_many_arguments)]
pub fn search_all_limited(
    idx: &Index,
    query: &str,
    mode: &str,
    sort: &str,
    desc: bool,
    exts: &[String],
    case_sensitive: bool,
    use_regex: bool,
    limit: usize,
    memory_limit_bytes: u64,
    max_content_file_bytes: u64,
) -> Result<UnifiedResult, String> {
    let idx_bytes = idx.approx_memory_bytes();
    if idx_bytes > memory_limit_bytes {
        return Err(format!(
            "index memory {} MB exceeds the {} MB limit — search stopped. Narrow the index roots, add excludes, or raise the memory limit in Settings, then rebuild the index.",
            idx_bytes / 1048576,
            memory_limit_bytes / 1048576
        ));
    }
    let rss = process_rss_bytes();
    // Allowance above the index cap for the app/runtime baseline.
    if rss > memory_limit_bytes + 256 * 1024 * 1024 {
        return Err(format!(
            "process memory {} MB exceeds the {} MB limit (+256 MB app allowance) — search stopped. Rebuild the index with narrower roots or raise the memory limit in Settings.",
            rss / 1048576,
            memory_limit_bytes / 1048576
        ));
    }
    let start = Instant::now();
    let empty_name = SearchResult {
        items: vec![],
        total: 0,
        elapsed_ms: 0,
        truncated: false,
    };
    let empty_content = SearchResult {
        items: vec![],
        total: 0,
        elapsed_ms: 0,
        truncated: false,
    };
    let name = if mode == "source" {
        empty_name
    } else {
        search_name(idx, query, sort, desc, limit)
    };
    let content = if mode == "name" {
        empty_content
    } else {
        search_content_indexed_limited(
            idx,
            query,
            exts,
            case_sensitive,
            use_regex,
            limit,
            max_content_file_bytes,
        )?
    };
    Ok(UnifiedResult {
        name,
        content,
        elapsed_ms: start.elapsed().as_millis() as u64,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn search_all(
    idx: &Index,
    query: &str,
    mode: &str,
    sort: &str,
    desc: bool,
    exts: &[String],
    case_sensitive: bool,
    use_regex: bool,
    limit: usize,
) -> Result<UnifiedResult, String> {
    search_all_limited(
        idx,
        query,
        mode,
        sort,
        desc,
        exts,
        case_sensitive,
        use_regex,
        limit,
        DEFAULT_MEMORY_LIMIT_MB * 1024 * 1024,
        DEFAULT_MAX_CONTENT_FILE_KB * 1024,
    )
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RefreshStats {
    pub reused_dirs: u64,
    pub rescanned_dirs: u64,
}

/// Incremental refresh under `limits`: directories whose mtime is unchanged
/// reuse their old child records (copied slice-to-arena, no String clones);
/// only changed directories are re-read.
pub fn refresh_index_limited(
    old: &Index,
    roots: &[String],
    excludes: &[String],
    limits: Limits,
) -> (Index, RefreshStats) {
    let roots = normalize_roots(roots);
    let ctx = WalkCtx::new(&roots, excludes);
    // Group old records by parent dir via a sorted u32 index (4 B/entry),
    // instead of a HashMap of Vecs with an allocation per directory.
    let mut order: Vec<u32> = (0..old.records.len() as u32).collect();
    order.sort_by(|a, b| {
        old.dir(*a as usize)
            .cmp(old.dir(*b as usize))
            .then_with(|| old.path(*a as usize).cmp(old.path(*b as usize)))
    });
    let children_of = |dir: &str| -> &[u32] {
        let lo = order.partition_point(|&i| old.dir(i as usize) < dir);
        let hi = order.partition_point(|&i| old.dir(i as usize) <= dir);
        &order[lo..hi]
    };

    let mut b = IndexBuilder::new(limits).with_roots(&roots);
    b.reserve(old.paths.len(), old.records.len());
    let mut stats = RefreshStats::default();
    let mut skipped = 0u64;
    'outer: for root in &roots {
        let rp = PathBuf::from(root);
        if !rp.is_dir() {
            continue;
        }
        let mut stack = vec![rp];
        while let Some(dir) = stack.pop() {
            if b.truncated() {
                break 'outer;
            }
            let dir_s = dir.to_string_lossy().into_owned();
            let mtime = dir_mtime_secs(&dir);
            b.set_dir_mtime(&dir_s, mtime);
            let unchanged = mtime != 0 && old.dir_mtime(&dir_s) == Some(mtime);
            if unchanged {
                let kids = children_of(&dir_s);
                if !kids.is_empty() || old.dir_mtime(&dir_s).is_some() {
                    stats.reused_dirs += 1;
                    for &ki in kids {
                        let i = ki as usize;
                        let r = old.records[i];
                        if !b.push(old.path(i), r.size, r.modified as i64, r.is_dir) {
                            break 'outer;
                        }
                        if r.is_dir && ctx.descend(Path::new(old.path(i)), old.name(i)) {
                            stack.push(PathBuf::from(old.path(i)));
                        }
                    }
                    continue;
                }
            }
            stats.rescanned_dirs += 1;
            let rd = match std::fs::read_dir(&dir) {
                Ok(r) => r,
                Err(_) => {
                    skipped += 1;
                    continue;
                }
            };
            for ent in rd.flatten() {
                let Ok(ft) = ent.file_type() else { continue };
                let name = ent.file_name().to_string_lossy().into_owned();
                let path = ent.path();
                let (size, modified) = entry_meta(&ent);
                if !b.push(&path.to_string_lossy(), size, modified, ft.is_dir()) {
                    break 'outer;
                }
                if ft.is_dir() && ctx.descend(&path, &name) {
                    stack.push(path);
                }
            }
        }
    }
    let mut idx = b.finish();
    idx.skipped_dirs = skipped;
    (idx, stats)
}

pub fn refresh_index(old: &Index, roots: &[String], excludes: &[String]) -> (Index, RefreshStats) {
    refresh_index_limited(old, roots, excludes, Limits::default())
}

pub fn open_path(path: &str) -> Result<(), String> {
    std::process::Command::new("xdg-open")
        .arg(path)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

pub fn open_folder_of(path: &str) -> Result<(), String> {
    let p = Path::new(path);
    let dir = if p.is_dir() {
        p
    } else {
        p.parent().unwrap_or(p)
    };
    open_path(&dir.to_string_lossy())
}
