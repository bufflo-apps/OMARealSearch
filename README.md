# OMA Real Search

![OMA-RealSearch screenshot](docs/screenshot.png)

Instant file-name search for the whole disk (Everything-style) plus source
code content search. OneMoreApp utility, Rust + Tauri.


## v6 (2026-12-23) — common progress status

- Index rebuild shows the common status window: roots being indexed, elapsed time, indeterminate bar (total unknown), then a completion notice with the index summary or an error notice. Auto-refresh shows it as a background job.
- A search that takes over 800 ms shows a searching window and finishes with name/source counts; fast typing searches stay clean with no popup.
- Memory caps and search behavior unchanged from v5. Bottom `omarealsearch-v6 · v0.6.0`. Build v6 only; v4 and below must not be built.
## Features
- **Name search**: build an index of your folders (home + mounted drives by
  default), then type and results appear instantly. Tokens are AND-matched,
  `ext:rs` filters extension, `dir:` shows folders only. Sort by
  name/path/size/date, double-click to open, right-click for
  open / open folder / copy path.
- **Source search**: grep-style content search over source/text files
  (rs, js, ts, py, go, java, c/cpp, html, css, md, ...), extension filter,
  case-sensitive and regex options, file + line number + preview.
- Index status (file count, last updated, skipped dirs), manual rebuild,
  auto refresh off by default (enable in Settings), excluded folder names
  (node_modules, target, .git, ... by default).
- 10 themes, English default / Korean saved.

Index and settings live in `~/.local/share/omarealsearch/`
(`index.bin`, `settings.json`; old `index.json` still loads). Nothing is scanned until you press
Rebuild Index; auto refresh only runs if you turn it on.

## Build
```sh
./build-appimage.sh --install-deps --install
```

## 한국어
디스크 전체 파일 이름 실시간 검색(Everything 방식)과 소스파일 내용 검색입니다.
인덱스 폴더는 홈+마운트 드라이브가 기본이고, 자동 갱신은 기본 꺼짐이라
설정에서 켜야 합니다. 제외 폴더(node_modules/target/.git 등)도 설정에서 바꿀 수 있어요.


## KDE Plasma panel widget (v2)

The app accepts a starting query, used by the OMA Real Search plasmoid:

    omarealsearch --query "ext:rs main"
    omarealsearch --source --query "search_name"

Bare words also work: `omarealsearch main.rs`.

## v3 unified search + speed
One search box shows file-name results first and source-content results
below (All / Name / Source modes). Speed work: lowercase haystack cached at
index time, parallel name and content search, content search over the index
(no disk walk), compact binary index, incremental refresh (only changed
folders re-read), 150ms input debounce, 200-row progressive rendering.
Index memory use is shown next to the file count.

## v4 build fix

Renamed local variables that shadowed the `initial_query` Tauri command (E0618). No feature change.

## v5 memory fix (emergency)

v4 was OOM-killed on Bufflo's PC at ~9.5 GB anon RSS. Causes: every entry
owned four heap Strings (name/path/dir/lowercase) and the app deep-cloned
the whole index for every search. v5 stores each path once in a byte arena
with one fixed-size record per entry, shares the index via `Arc` (no deep
clones), and enforces hard caps while building: memory limit (default
1024 MB), max entries (default 2,000,000), max source file size (default
1024 KB) — all in Settings. Hitting a cap stops the walk and flags a
partial index with a warning instead of running into OOM; search also
refuses to run over the cap. Content search streams line by line, skips
oversized files, and stops once the result limit is reached. System
folders (/proc, /sys, /dev, /run, /snap) and nested mount points are
never walked, and duplicate/nested roots are merged. The header shows
index MB / limit and actual process RSS. Synthetic 1M entries: v4 index
327 MB RSS (626 MB with one search clone) vs v5 69 MB RSS delta.
Old `index.bin` (ORS3) still loads, streamed and capped.
