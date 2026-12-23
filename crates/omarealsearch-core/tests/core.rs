use omarealsearch_core as core;
use std::path::PathBuf;

fn sample(tag: &str) -> PathBuf {
    let base = std::env::temp_dir().join(format!("ors-test-{}-{}", std::process::id(), tag));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(base.join("src/nested")).unwrap();
    std::fs::create_dir_all(base.join("node_modules/pkg")).unwrap();
    std::fs::create_dir_all(base.join("docs")).unwrap();
    std::fs::write(
        base.join("src/main.rs"),
        "fn main() {\n    println!(\"HelloSearch\");\n}\n",
    )
    .unwrap();
    std::fs::write(
        base.join("src/nested/util.py"),
        "def hellosearch():\n    return 42\n",
    )
    .unwrap();
    std::fs::write(base.join("docs/readme.md"), "# Notes\nnothing here\n").unwrap();
    std::fs::write(base.join("photo.png"), [0u8, 1, 2, 3]).unwrap();
    std::fs::write(
        base.join("node_modules/pkg/index.js"),
        "HelloSearch in excluded\n",
    )
    .unwrap();
    base
}

#[test]
fn index_and_name_search() {
    let base = sample("IDX");
    let roots = vec![base.to_string_lossy().into_owned()];
    let excludes: Vec<String> = core::DEFAULT_EXCLUDES
        .iter()
        .map(|s| s.to_string())
        .collect();
    let idx = core::build_index(&roots, &excludes);
    // excluded folder itself is listed, its contents are not
    assert!((0..idx.len()).any(|i| idx.name(i) == "main.rs"));
    assert!(
        !(0..idx.len()).any(|i| idx.name(i) == "index.js"),
        "node_modules contents must be excluded"
    );

    let r = core::search_name(&idx, "main", "name", false, 100);
    assert_eq!(r.total, 1);
    assert_eq!(r.items[0].name, "main.rs");

    let r = core::search_name(&idx, "ext:py", "name", false, 100);
    assert_eq!(r.total, 1);
    assert_eq!(r.items[0].name, "util.py");

    let r = core::search_name(&idx, "nested util", "name", false, 100);
    assert_eq!(r.total, 1, "tokens are AND-matched over name+path");

    let r = core::search_name(&idx, "dir:", "name", false, 100);
    assert!(r.items.iter().all(|e| e.is_dir) && r.total >= 3);
}

#[test]
fn content_search_case_and_ext() {
    let base = sample("CONTENT");
    let roots = vec![base.to_string_lossy().into_owned()];
    let excludes: Vec<String> = core::DEFAULT_EXCLUDES
        .iter()
        .map(|s| s.to_string())
        .collect();

    let r = core::search_content(&roots, "hellosearch", &[], false, false, &excludes, 100).unwrap();
    assert_eq!(
        r.total, 2,
        "rs + py, excluded js not counted: {:?}",
        r.items
    );
    assert!(r
        .items
        .iter()
        .any(|h| h.path.ends_with("main.rs") && h.line == 2));

    let r = core::search_content(&roots, "HelloSearch", &[], true, false, &excludes, 100).unwrap();
    assert_eq!(r.total, 1, "case sensitive keeps only main.rs");

    let r = core::search_content(
        &roots,
        "hellosearch",
        &["py".into()],
        false,
        false,
        &excludes,
        100,
    )
    .unwrap();
    assert_eq!(r.total, 1);
    assert!(r.items[0].path.ends_with("util.py"));
}

#[test]
fn content_search_regex_and_bad_regex() {
    let base = sample("REGEX");
    let roots = vec![base.to_string_lossy().into_owned()];
    let excludes: Vec<String> = core::DEFAULT_EXCLUDES
        .iter()
        .map(|s| s.to_string())
        .collect();
    let r = core::search_content(&roots, r"return\s+42", &[], false, true, &excludes, 100).unwrap();
    assert_eq!(r.total, 1);
    assert!(core::search_content(&roots, "(", &[], false, true, &excludes, 100).is_err());
}

#[test]
fn settings_default_auto_refresh_off() {
    let s = core::Settings::default();
    assert!(!s.auto_refresh, "auto refresh must default off");
    assert!(s.excludes.iter().any(|e| e == "node_modules"));
    assert!(!s.roots.is_empty());
}

#[test]
fn unified_binary_and_refresh() {
    let base = sample("UNIFIED");
    let roots = vec![base.to_string_lossy().into_owned()];
    let excludes: Vec<String> = core::DEFAULT_EXCLUDES
        .iter()
        .map(|s| s.to_string())
        .collect();
    let idx = core::build_index(&roots, &excludes);
    // one query finds both a file name and source content
    let r = core::search_all(&idx, "main", "all", "name", false, &[], false, false, 100).unwrap();
    assert!(r.name.items.iter().any(|e| e.name == "main.rs"));
    let r = core::search_all(
        &idx,
        "hellosearch",
        "all",
        "name",
        false,
        &[],
        false,
        false,
        100,
    )
    .unwrap();
    assert_eq!(r.content.total, 2);
    let r = core::search_all(
        &idx,
        "hellosearch",
        "name",
        "name",
        false,
        &[],
        false,
        false,
        100,
    )
    .unwrap();
    assert_eq!(r.content.total, 0, "name mode skips content");
    // binary roundtrip keeps entries
    let bytes = core::index_to_bytes(&idx);
    let back = core::index_from_bytes(&bytes).unwrap();
    assert_eq!(back.len(), idx.len());
    assert!((0..back.len()).any(|i| back.name(i) == "main.rs"));
    // refresh reuses unchanged dirs and sees a new file after dir change
    let (idx2, stats) = core::refresh_index(&idx, &roots, &excludes);
    assert_eq!(idx2.len(), idx.len());
    assert!(stats.reused_dirs >= 1, "unchanged dirs reused: {:?}", stats);
}

#[test]
fn memory_cap_truncates_instead_of_oom() {
    // Entry cap: stops, flags partial, keeps what fit.
    let mut b = core::IndexBuilder::new(core::Limits {
        memory_bytes: 1024 * 1024 * 1024,
        max_entries: 100,
    });
    let mut accepted = 0;
    for i in 0..10_000 {
        if b.push(
            &format!("/home/z/data/dir{}/file{i}.rs", i % 50),
            10,
            0,
            false,
        ) {
            accepted += 1;
        } else {
            break;
        }
    }
    assert_eq!(accepted, 100);
    let idx = b.finish();
    assert!(idx.truncated && idx.limit_reason.is_some());
    assert_eq!(idx.len(), 100);

    // Byte cap: a 1 MB budget cannot hold 100k long paths.
    let mut b = core::IndexBuilder::new(core::Limits {
        memory_bytes: 1024 * 1024,
        max_entries: 10_000_000,
    });
    for i in 0..100_000 {
        if !b.push(
            &format!("/home/z/very/long/path/segment/{i}/some-file-name-{i}.rs"),
            10,
            0,
            false,
        ) {
            break;
        }
    }
    let idx = b.finish();
    assert!(idx.truncated, "byte cap must trip");
    assert!(
        idx.approx_memory_bytes() <= 1024 * 1024,
        "resident index {} must stay under cap",
        idx.approx_memory_bytes()
    );

    // Search refuses an over-cap index with guidance instead of running.
    let err = core::search_all_limited(
        &idx,
        "file",
        "all",
        "name",
        false,
        &[],
        false,
        false,
        10,
        1024, // absurdly small limit
        1024 * 1024,
    )
    .unwrap_err();
    assert!(err.contains("exceeds"), "{err}");
}

#[test]
fn compact_index_memory_per_entry() {
    let mut b = core::IndexBuilder::new(core::Limits::default());
    for i in 0..100_000 {
        assert!(b.push(
            &format!("/home/z/data/dir{}/file{}-data.rs", i % 5000, i),
            1000,
            1_700_000_000,
            false,
        ));
    }
    let idx = b.finish();
    let per = idx.approx_memory_bytes() as f64 / idx.len() as f64;
    // Path stored once (~38 B) + 24 B record; v4 held name+path+dir+lower
    // as four heap Strings (well over 200 B/entry with allocator overhead).
    assert!(per < 80.0, "bytes/entry {per:.1} must stay compact");
    assert!(!idx.truncated);
}

#[test]
fn content_search_caps_and_large_file_skip() {
    let base = sample("CAPS");
    // A source file over the size cap must be skipped, hits capped early.
    let big = base.join("src/big.rs");
    std::fs::write(&big, "needleword\n".repeat(200_000)).unwrap(); // ~2.2 MB
    let roots = vec![base.to_string_lossy().into_owned()];
    let excludes: Vec<String> = core::DEFAULT_EXCLUDES
        .iter()
        .map(|s| s.to_string())
        .collect();
    let idx = core::build_index(&roots, &excludes);
    let r = core::search_content_indexed_limited(
        &idx,
        "needleword",
        &[],
        false,
        false,
        10,
        1024 * 1024,
    )
    .unwrap();
    assert_eq!(r.total, 0, "oversized file skipped: {:?}", r.items);
    // Limit stops scanning: many hits, only `limit` returned, truncated set.
    let many = base.join("src/many.rs");
    std::fs::write(&many, "needleword\n".repeat(5_000)).unwrap();
    let idx = core::build_index(&roots, &excludes);
    let r = core::search_content_indexed_limited(
        &idx,
        "needleword",
        &[],
        false,
        false,
        10,
        1024 * 1024,
    )
    .unwrap();
    assert_eq!(r.items.len(), 10);
    assert!(r.truncated);
}

#[test]
fn system_roots_and_nested_roots_normalized() {
    let roots = core::normalize_roots(&[
        "/proc".into(),
        "/sys/kernel".into(),
        "/home/z".into(),
        "/home/z/data".into(),
        "/home/z".into(),
        "/mnt/data".into(),
    ]);
    assert_eq!(roots, vec!["/home/z".to_string(), "/mnt/data".to_string()]);
    let s = core::Settings::default();
    assert_eq!(s.memory_limit_mb, 1024);
    assert_eq!(s.max_entries, 2_000_000);
    // Old settings JSON without the new fields still loads with defaults.
    let old: core::Settings = serde_json::from_str(
        r#"{"roots":["/home/z"],"excludes":[],"auto_refresh":false,
            "refresh_minutes":30,"lang":"ko","theme":"navy"}"#,
    )
    .unwrap();
    assert_eq!(old.memory_limit_mb, 1024);
}

#[test]
fn old_ors3_index_still_loads_capped() {
    fn varint(out: &mut Vec<u8>, mut v: u64) {
        loop {
            let b = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                out.push(b);
                break;
            }
            out.push(b | 0x80);
        }
    }
    fn s(out: &mut Vec<u8>, v: &str) {
        varint(out, v.len() as u64);
        out.extend_from_slice(v.as_bytes());
    }
    let mut data = b"ORS3".to_vec();
    varint(&mut data, 1_700_000_000); // built_at
    varint(&mut data, 0); // skipped
    varint(&mut data, 1);
    s(&mut data, "/home/z");
    varint(&mut data, 0); // dir mtimes
    varint(&mut data, 2);
    for (path, size) in [("/home/z/a.rs", 10u64), ("/home/z/b.txt", 20)] {
        s(&mut data, path);
        varint(&mut data, size);
        varint(&mut data, 1_700_000_000);
        data.push(0);
    }
    let idx = core::index_from_bytes(&data).unwrap();
    assert_eq!(idx.len(), 2);
    assert_eq!(idx.name(0), "a.rs");
    // Same bytes under a tiny entry cap load partial instead of blowing up.
    let idx = core::index_from_bytes_limited(
        &data,
        core::Limits {
            memory_bytes: 1024 * 1024,
            max_entries: 1,
        },
    )
    .unwrap();
    assert_eq!(idx.len(), 1);
    assert!(idx.truncated);
}
