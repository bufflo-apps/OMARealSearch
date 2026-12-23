//! Memory + speed bench, synthetic data.
//!   cargo run --release --example bench            (new compact index, 300k + 1M)
//!   cargo run --release --example bench -- old 1000000   (v4 four-String entries)
//!   cargo run --release --example bench -- new 1000000   (v5 arena index)
//! Run old/new in separate processes so RSS numbers are comparable.
use omarealsearch_core as core;
use std::time::Instant;

fn synth_path(i: usize) -> (String, String, String) {
    let dir = format!("/home/z/data/dir{}", i % 5000);
    let name = format!(
        "file{}-{}.{}",
        i,
        if i % 97 == 0 { "searchme" } else { "data" },
        ["rs", "js", "txt", "zip", "jpg"][i % 5]
    );
    let path = format!("{dir}/{name}");
    (dir, name, path)
}

fn rss_mb() -> f64 {
    core::process_rss_bytes() as f64 / 1048576.0
}

/// v4 entry shape: four heap Strings per file (name/path/dir/lower).
struct OldEntry {
    name: String,
    path: String,
    dir: String,
    lower: String,
    #[allow(dead_code)]
    size: u64,
    #[allow(dead_code)]
    modified: i64,
    #[allow(dead_code)]
    is_dir: bool,
}

fn bench_old(n: usize) {
    let base = rss_mb();
    let t = Instant::now();
    let mut entries: Vec<OldEntry> = Vec::with_capacity(n);
    for i in 0..n {
        let (dir, name, path) = synth_path(i);
        entries.push(OldEntry {
            lower: format!("{} {}", name.to_lowercase(), path.to_lowercase()),
            name,
            path,
            dir,
            size: 1000,
            modified: 1_700_000_000,
            is_dir: false,
        });
    }
    let build = t.elapsed();
    let rss_index = rss_mb();
    // v4 search_all deep-cloned the whole index per query: measure one clone.
    let t = Instant::now();
    let cloned: Vec<OldEntry> = entries
        .iter()
        .map(|e| OldEntry {
            name: e.name.clone(),
            path: e.path.clone(),
            dir: e.dir.clone(),
            lower: e.lower.clone(),
            size: e.size,
            modified: e.modified,
            is_dir: e.is_dir,
        })
        .collect();
    let clone_t = t.elapsed();
    println!(
        "old(v4) n={n} build={build:?} rss-index={rss_index:.0} MB (delta {:.0} MB) one-search-clone={clone_t:?} rss-with-clone={:.0} MB entries={}",
        rss_index - base,
        rss_mb(),
        cloned.len()
    );
    std::hint::black_box(&entries);
    std::hint::black_box(&cloned);
}

fn bench_new(n: usize) {
    let base = rss_mb();
    let t = Instant::now();
    let mut b = core::IndexBuilder::new(core::Limits::default());
    for i in 0..n {
        let (_, _, path) = synth_path(i);
        assert!(b.push(&path, 1000, 1_700_000_000, false));
    }
    let idx = b.finish();
    let build = t.elapsed();
    let t = Instant::now();
    let r = core::search_name(&idx, "searchme", "name", false, 500);
    let search_t = t.elapsed();
    let t = Instant::now();
    let r2 = core::search_name(&idx, "file", "name", false, 500);
    let common_t = t.elapsed();
    let rss_before_bin = rss_mb();
    let bin = core::index_to_bytes(&idx);
    println!(
        "new(v5) n={n} build={build:?} index={:.1} MB ({:.1} B/entry) rss={:.0} MB (delta {:.0} MB) search={search_t:?} total={} common={common_t:?} total={} bin={:.1} MB truncated={}",
        idx.approx_memory_bytes() as f64 / 1048576.0,
        idx.approx_memory_bytes() as f64 / n as f64,
        rss_before_bin,
        rss_before_bin - base,
        r.total,
        r2.total,
        bin.len() as f64 / 1048576.0,
        idx.truncated
    );
    std::hint::black_box(&idx);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(|s| s.as_str()) {
        Some("old") => bench_old(args.get(1).and_then(|s| s.parse().ok()).unwrap_or(300_000)),
        Some("new") => bench_new(args.get(1).and_then(|s| s.parse().ok()).unwrap_or(300_000)),
        _ => {
            bench_new(300_000);
            bench_new(1_000_000);
            let base = std::env::temp_dir().join("ors-bench-content");
            let _ = std::fs::remove_dir_all(&base);
            for d in 0..200 {
                let dir = base.join(format!("d{d}"));
                std::fs::create_dir_all(&dir).unwrap();
                for f in 0..100 {
                    let body = (0..50)
                        .map(|i| format!("line {i} some code here\n"))
                        .collect::<String>()
                        + if f == 7 { "needleword here\n" } else { "" };
                    std::fs::write(dir.join(format!("f{f}.rs")), body).unwrap();
                }
            }
            let roots = vec![base.to_string_lossy().into_owned()];
            let excludes: Vec<String> = core::DEFAULT_EXCLUDES
                .iter()
                .map(|s| s.to_string())
                .collect();
            let cidx = core::build_index(&roots, &excludes);
            let t = Instant::now();
            let r =
                core::search_content_indexed(&cidx, "needleword", &[], false, false, 500).unwrap();
            println!(
                "content indexed 20k files: {:?} total={} index={} entries {:.1} MB",
                t.elapsed(),
                r.total,
                cidx.len(),
                cidx.approx_memory_bytes() as f64 / 1048576.0
            );
            let t = Instant::now();
            let (idx2, stats) = core::refresh_index(&cidx, &roots, &excludes);
            println!(
                "refresh incremental: {:?} entries={} reused={} rescanned={}",
                t.elapsed(),
                idx2.len(),
                stats.reused_dirs,
                stats.rescanned_dirs
            );
        }
    }
}
