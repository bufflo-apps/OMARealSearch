use omarealsearch_core as core;
use serde::Serialize;
use std::sync::{Arc, Mutex};

struct State {
    index: Mutex<Option<Arc<core::Index>>>,
    settings: Mutex<core::Settings>,
    initial_query: String,
    initial_source: bool,
}

/// Parse `--query <text>`, `--query=<text>`, `--source`, and bare words as query.
/// Used by the KDE Plasma panel widget: omarealsearch --query "ext:rs main"
pub fn parse_args<I: IntoIterator<Item = String>>(args: I) -> (String, bool) {
    let mut query: Vec<String> = Vec::new();
    let mut source = false;
    let mut it = args.into_iter().peekable();
    while let Some(a) = it.next() {
        if a == "--query" || a == "-q" {
            if let Some(v) = it.next() {
                query.push(v);
            }
        } else if let Some(v) = a.strip_prefix("--query=") {
            query.push(v.to_string());
        } else if a == "--source" || a == "-s" {
            source = true;
        } else if a == "--" {
            query.extend(it.by_ref());
        } else if !a.starts_with('-') {
            query.push(a);
        }
    }
    (query.join(" "), source)
}

#[derive(Serialize)]
struct InitialQuery {
    query: String,
    source: bool,
}

#[tauri::command]
fn initial_query(state: tauri::State<State>) -> InitialQuery {
    InitialQuery {
        query: state.initial_query.clone(),
        source: state.initial_source,
    }
}

#[derive(Serialize)]
struct IndexStatus {
    memory_mb: f64,
    rss_mb: f64,
    memory_limit_mb: u64,
    truncated: bool,
    limit_reason: Option<String>,
    files: usize,
    built_at: i64,
    roots: Vec<String>,
    skipped_dirs: u64,
    has_index: bool,
}

fn status_of(idx: &Option<Arc<core::Index>>, settings: &core::Settings) -> IndexStatus {
    match idx {
        Some(i) => IndexStatus {
            memory_mb: i.approx_memory_bytes() as f64 / 1048576.0,
            rss_mb: core::process_rss_bytes() as f64 / 1048576.0,
            memory_limit_mb: settings.memory_limit_mb,
            truncated: i.truncated,
            limit_reason: i.limit_reason.clone(),
            files: i.len(),
            built_at: i.built_at,
            roots: i.roots.clone(),
            skipped_dirs: i.skipped_dirs,
            has_index: true,
        },
        None => IndexStatus {
            memory_mb: 0.0,
            rss_mb: core::process_rss_bytes() as f64 / 1048576.0,
            memory_limit_mb: settings.memory_limit_mb,
            truncated: false,
            limit_reason: None,
            files: 0,
            built_at: 0,
            roots: vec![],
            skipped_dirs: 0,
            has_index: false,
        },
    }
}

#[tauri::command]
fn get_settings(state: tauri::State<State>) -> core::Settings {
    state.settings.lock().unwrap().clone()
}

#[tauri::command]
fn save_settings(state: tauri::State<State>, settings: core::Settings) -> Result<(), String> {
    core::save_settings(&settings)?;
    *state.settings.lock().unwrap() = settings;
    Ok(())
}

#[tauri::command]
fn index_status(state: tauri::State<State>) -> IndexStatus {
    let settings = state.settings.lock().unwrap().clone();
    status_of(&state.index.lock().unwrap(), &settings)
}

#[tauri::command]
async fn rebuild_index(state: tauri::State<'_, State>) -> Result<IndexStatus, String> {
    let settings = state.settings.lock().unwrap().clone();
    // Take the old index out instead of cloning it: v4 deep-cloned the
    // whole index here and on every search, which is what OOM-killed it.
    let old = state.index.lock().unwrap().take();
    let limits = settings.limits();
    let idx = tauri::async_runtime::spawn_blocking(move || {
        // Incremental when roots match: only changed dirs are re-read.
        let idx = match &old {
            Some(o) if o.roots == core::normalize_roots(&settings.roots) => {
                core::refresh_index_limited(o, &settings.roots, &settings.excludes, limits).0
            }
            _ => core::build_index_limited(&settings.roots, &settings.excludes, limits),
        };
        let _ = core::save_index(&idx);
        idx
    })
    .await
    .map_err(|e| e.to_string())?;
    let idx = Arc::new(idx);
    let st = status_of(&Some(idx.clone()), &state.settings.lock().unwrap());
    *state.index.lock().unwrap() = Some(idx);
    Ok(st)
}

#[tauri::command]
fn search_name(
    state: tauri::State<State>,
    query: String,
    sort: String,
    desc: bool,
) -> Result<core::SearchResult<core::Entry>, String> {
    let idx = state
        .index
        .lock()
        .unwrap()
        .clone()
        .ok_or("no index yet — build the index first")?;
    Ok(core::search_name(&idx, &query, &sort, desc, 500))
}

#[tauri::command]
async fn search_content(
    state: tauri::State<'_, State>,
    roots: Vec<String>,
    query: String,
    exts: Vec<String>,
    case_sensitive: bool,
    use_regex: bool,
) -> Result<core::SearchResult<core::ContentHit>, String> {
    let settings = state.settings.lock().unwrap().clone();
    let excludes = settings.excludes.clone();
    let index = state.index.lock().unwrap().clone(); // Arc clone, not deep
    tauri::async_runtime::spawn_blocking(move || match (&index, roots.is_empty()) {
        (Some(idx), true) => core::search_content_indexed_limited(
            idx,
            &query,
            &exts,
            case_sensitive,
            use_regex,
            1000,
            settings.content_limit_bytes(),
        ),
        _ => {
            let roots = if roots.is_empty() {
                core::default_roots()
            } else {
                roots
            };
            let idx = core::build_index_limited(&roots, &excludes, settings.limits());
            core::search_content_indexed_limited(
                &idx,
                &query,
                &exts,
                case_sensitive,
                use_regex,
                1000,
                settings.content_limit_bytes(),
            )
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn search_all(
    state: tauri::State<'_, State>,
    query: String,
    mode: String,
    sort: String,
    desc: bool,
    exts: Vec<String>,
    case_sensitive: bool,
    use_regex: bool,
) -> Result<core::UnifiedResult, String> {
    let settings = state.settings.lock().unwrap().clone();
    let index = state
        .index
        .lock()
        .unwrap()
        .clone() // Arc clone only; v4 deep-cloned the index per keystroke
        .ok_or("no index yet — build the index first")?;
    tauri::async_runtime::spawn_blocking(move || {
        core::search_all_limited(
            &index,
            &query,
            &mode,
            &sort,
            desc,
            &exts,
            case_sensitive,
            use_regex,
            500,
            settings.limits().memory_bytes,
            settings.content_limit_bytes(),
        )
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn open_path(path: String) -> Result<(), String> {
    core::open_path(&path)
}

#[tauri::command]
fn open_folder(path: String) -> Result<(), String> {
    core::open_folder_of(&path)
}

#[tauri::command]
fn default_roots() -> Vec<String> {
    core::default_roots()
}

pub fn run() {
    let (start_query, start_source) = parse_args(std::env::args().skip(1));
    let settings = core::load_settings();
    let index = core::load_index_limited(settings.limits()).map(Arc::new);
    tauri::Builder::default()
        .manage(State {
            index: Mutex::new(index),
            settings: Mutex::new(settings),
            initial_query: start_query,
            initial_source: start_source,
        })
        .invoke_handler(tauri::generate_handler![
            get_settings,
            save_settings,
            index_status,
            rebuild_index,
            search_name,
            search_content,
            search_all,
            open_path,
            open_folder,
            default_roots,
            initial_query
        ])
        .run(tauri::generate_context!())
        .expect("error while running OMA Real Search");
}
