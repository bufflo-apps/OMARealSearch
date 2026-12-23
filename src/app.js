"use strict";
/* ===== Common progress status window (2026-12-23, all Bufflo/OMA apps) =====
   Fixed cute panel: job name, current item, % + bar, done/total count,
   elapsed time. Completion stays with a Close button (auto-hides after 8s);
   errors stay until closed. Unknown total = animated indeterminate bar,
   never a fake %. Background jobs (folder-size calc, auto index refresh)
   never overwrite a foreground job or a completion/error notice. */
const OMAProgress = (() => {
  let box = null, cur = null, bg = null, tick = null, autoHide = null;
  const ko = () => (document.documentElement.lang || "").startsWith("ko");
  const L = () => ko()
    ? { done: "완료 ✔", error: "오류", close: "닫기", elapsed: "경과", working: "작업 중…" }
    : { done: "Done ✔", error: "Error", close: "Close", elapsed: "elapsed", working: "Working…" };
  function ensure() {
    if (box) return box;
    box = document.createElement("div");
    box.className = "oma-prog"; box.hidden = true;
    box.setAttribute("role", "status"); box.setAttribute("aria-live", "polite");
    box.innerHTML = '<div class="oma-prog-head"><span class="oma-prog-title"></span>' +
      '<button type="button" class="oma-prog-close"></button></div>' +
      '<div class="oma-prog-current"></div>' +
      '<div class="oma-prog-bar"><div class="oma-prog-fill"></div></div>' +
      '<div class="oma-prog-meta"></div>';
    box.querySelector(".oma-prog-close").onclick = () => dismiss();
    document.body.appendChild(box);
    return box;
  }
  const fmtElapsed = (ms) => {
    const s = Math.max(0, Math.round(ms / 1000));
    return s < 60 ? s + "s" : Math.floor(s / 60) + ":" + String(s % 60).padStart(2, "0");
  };
  function render() {
    if (!cur) { if (box) box.hidden = true; return; }
    ensure(); box.hidden = false;
    box.className = "oma-prog" + (cur.mode === "done" ? " is-done" : cur.mode === "error" ? " is-error" : "");
    box.querySelector(".oma-prog-title").textContent =
      (cur.mode === "done" ? L().done + " · " : cur.mode === "error" ? L().error + " · " : "") + cur.title;
    box.querySelector(".oma-prog-current").textContent = cur.current || "";
    const fill = box.querySelector(".oma-prog-fill");
    const pct = cur.mode === "done" ? 100
      : (cur.total > 0 && cur.done != null) ? Math.min(100, Math.round(cur.done * 100 / cur.total)) : null;
    fill.className = "oma-prog-fill" + (pct == null && cur.mode === "run" ? " indeterminate" : "");
    fill.style.width = pct == null ? "" : pct + "%";
    const parts = [];
    if (cur.total > 0) parts.push((cur.done || 0) + " / " + cur.total);
    else if (cur.done != null && cur.done > 0) parts.push(String(cur.done));
    if (pct != null && cur.mode === "run") parts.push(pct + "%");
    if (cur.mode === "run") parts.push(L().working);
    parts.push(L().elapsed + " " + fmtElapsed((cur.finishedAt || Date.now()) - cur.startedAt));
    box.querySelector(".oma-prog-meta").textContent = parts.join(" · ");
    const btn = box.querySelector(".oma-prog-close");
    btn.textContent = "✕ " + L().close;
    btn.hidden = cur.mode === "run";
  }
  function armTick() {
    if (tick) return;
    tick = setInterval(() => { if (cur && cur.mode === "run") render(); }, 500);
  }
  function dismiss() {
    cur = null; clearTimeout(autoHide);
    if (bg && bg.mode === "run") { cur = bg; bg = null; }
    render();
  }
  function finish(job, mode, msg) {
    job.mode = mode; job.finishedAt = Date.now();
    if (msg) job.current = String(msg);
    if (mode === "done" && job.total > 0) job.done = job.total;
    if (bg === job) bg = null;
    if (cur === job) {
      render(); clearTimeout(autoHide);
      if (mode === "done") autoHide = setTimeout(dismiss, 8000);
    } else if (!cur) { cur = job; finish(job, mode, msg); }
    // else: a foreground notice is showing; this background result is
    // dropped rather than overwriting it (status bar still has the text).
  }
  function start(title, opts = {}) {
    const job = { title: String(title || ""), current: opts.current || "",
      done: opts.done != null ? opts.done : (opts.total > 0 ? 0 : null),
      total: opts.total || 0, mode: "run", startedAt: Date.now(), finishedAt: 0,
      background: !!opts.background };
    if (job.background && cur) { bg = job; }
    else { cur = job; clearTimeout(autoHide); render(); }
    armTick();
    return {
      update(done, total, current) {
        if (done != null) job.done = done;
        if (total != null) job.total = total;
        if (current != null) job.current = String(current);
        if (cur === job) render();
      },
      setTitle(t2) { job.title = String(t2); if (cur === job) render(); },
      done(msg) { finish(job, "done", msg); },
      error(msg) { finish(job, "error", msg); },
      hide() { if (bg === job) bg = null; if (cur === job) dismiss(); },
    };
  }
  async function wrap(title, fn, opts = {}) {
    const h = start(title, opts);
    try {
      const r = await fn(h);
      h.done(typeof opts.doneMsg === "function" ? opts.doneMsg(r) : opts.doneMsg);
      return r;
    } catch (e) { h.error(String(e)); throw e; }
  }
  return { start, wrap,
    update(d, t2, c) { if (cur && cur.mode === "run") { if (d != null) cur.done = d; if (t2 != null) cur.total = t2; if (c != null) cur.current = String(c); render(); } },
    done(msg) { if (cur) finish(cur, "done", msg); else { const h = start(msg || L().done); h.done(msg); } },
    error(msg) { if (cur) finish(cur, "error", msg); else { const h = start(L().error); h.error(msg); } },
    hide() { dismiss(); },
    isRunning() { return !!(cur && cur.mode === "run"); } };
})();
const $ = (id) => document.getElementById(id);
const invoke = window.__TAURI__?.core?.invoke;
const DEMO = !invoke;

const THEMES = ["black","dark-green","navy","dark-gray","caramel","light-gray","slate","beige-pink","lavender","clean-white"];
const I18N = {
  en: { modeAll:"All", tabName:"Name", tabSource:"Source", nameGroup:"File names", srcGroup:"Source content", more:"Show more", rebuild:"Rebuild Index", settings:"Settings",
    colName:"Name", colPath:"Path", colSize:"Size", colDate:"Modified", colFile:"File", colLine:"Line",
    colText:"Text", case:"Case", regex:"Regex", search:"Search", srcRoot:"Folder",
    ctxOpen:"Open", ctxFolder:"Open Folder", ctxCopy:"Copy Path",
    roots:"Index roots (one per line)", excludes:"Excluded folder names (comma separated)",
    autoRefresh:"Auto refresh index", every:"every", minutes:"minutes", cancel:"Cancel", save:"Save",
    noIndex:"No index yet — press Rebuild Index", indexing:"Building index…", searching:"Searching…",
    objects:"objects", hits:"hits", inMs:"ms", copied:"Path copied", indexOf:"Index", files:"files",
    updated:"updated", skipped:"skipped dirs", showing:"showing first",
    memLimit:"Memory limit (MB)", maxEntries:"Max index entries",
    maxContentKb:"Max source file (KB)", partial:"PARTIAL index (cap reached)" },
  ko: { modeAll:"전체", tabName:"이름", tabSource:"소스", nameGroup:"파일 이름", srcGroup:"소스 내용", more:"더 보기", rebuild:"인덱스 다시 만들기", settings:"설정",
    colName:"이름", colPath:"경로", colSize:"크기", colDate:"수정일", colFile:"파일", colLine:"줄",
    colText:"내용", case:"대소문자", regex:"정규식", search:"검색", srcRoot:"폴더",
    ctxOpen:"열기", ctxFolder:"폴더 열기", ctxCopy:"경로 복사",
    roots:"인덱스 폴더 (한 줄에 하나)", excludes:"제외 폴더 이름 (쉼표 구분)",
    autoRefresh:"인덱스 자동 갱신", every:"간격", minutes:"분", cancel:"취소", save:"저장",
    noIndex:"인덱스가 아직 없어요 — 인덱스 다시 만들기를 눌러주세요", indexing:"인덱스 만드는 중…",
    searching:"검색 중…", objects:"개", hits:"건", inMs:"ms", copied:"경로 복사했어요", indexOf:"인덱스",
    files:"파일", updated:"갱신", skipped:"건너뜀", showing:"앞부분만 표시",
    memLimit:"메모리 상한 (MB)", maxEntries:"인덱스 최대 항목 수",
    maxContentKb:"소스 파일 최대 크기 (KB)", partial:"부분 인덱스 (상한 도달)" },
};
let lang = localStorage.getItem("ors-lang") || "en";
let theme = localStorage.getItem("ors-theme") || "caramel";
let settings = null, sortKey = "name", sortDesc = false, ctxPath = "", autoTimer = null, mode = "all";
let lastName = null, lastSrc = null, shownName = 200, shownSrc = 200;
const t = (k) => (I18N[lang] || I18N.en)[k] || k;

const DEMO_ENTRIES = [
  ["main.rs","/home/z/bufflo/src/omarealsearch/src/main.rs",4210,"2026-12-22 21:40",0],
  ["lib.rs","/home/z/bufflo/src/omarealsearch/crates/core/src/lib.rs",12876,"2026-12-22 21:41",0],
  ["app.js","/home/z/bufflo/src/omarealsearch/src/app.js",9130,"2026-12-22 21:42",0],
  ["index.html","/home/z/bufflo/src/omarealsearch/src/index.html",3736,"2026-12-22 21:42",0],
  ["Cargo.toml","/home/z/bufflo/src/omarealsearch/src-tauri/Cargo.toml",512,"2026-12-22 21:39",0],
  ["treemap-261221-v47.zip","/home/z/bufflo/zip/treemap-261221-v47.zip",184320,"2026-12-21 23:10",0],
  ["musenews-261222-v21.zip","/home/z/bufflo/zip/musenews-261222-v21.zip",68874,"2026-12-22 20:31",0],
  ["omaview-261222-v1.zip","/home/z/bufflo/zip/omaview-261222-v1.zip",134650,"2026-12-22 20:07",0],
  ["photo-2026.jpg","/home/z/Pictures/photo-2026.jpg",2841102,"2026-12-20 18:02",0],
  ["src","/home/z/bufflo/src/omarealsearch/src",0,"2026-12-22 21:42",1],
  ["notes.md","/home/z/Documents/notes.md",2210,"2026-12-19 09:15",0],
  ["backup-261222.tar.gz","/mnt/data/backup/backup-261222.tar.gz",912384512,"2026-12-22 03:00",0],
].map(([name,path,size,date,is_dir]) => ({name,path,dir:path.slice(0,path.lastIndexOf("/")),size,
  modified:Date.parse(date)/1000,is_dir:!!is_dir}));

function applyI18n(){
  document.documentElement.lang = lang;
  document.querySelectorAll("[data-i18n]").forEach(el => el.textContent = t(el.dataset.i18n));
  $("langSel").value = lang;
}
function fmtSize(n){
  if(!n) return "";
  const u=["B","KB","MB","GB","TB"]; let i=0;
  while(n>=1024 && i<u.length-1){ n/=1024; i++; }
  return (i? n.toFixed(1): n) + " " + u[i];
}
function fmtDate(sec){
  if(!sec) return "";
  const d=new Date(sec*1000), p=(x)=>String(x).padStart(2,"0");
  return `${d.getFullYear()}-${p(d.getMonth()+1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
}
function status(msg){ $("statusText").textContent = msg; }

async function loadSettings(){
  if(DEMO){
    settings = { roots:["/home/z","/mnt/data"], excludes:["node_modules","target",".git"],
      auto_refresh:false, refresh_minutes:30, lang, theme,
      memory_limit_mb:1024, max_entries:2000000, max_content_file_kb:1024 };
  } else {
    settings = await invoke("get_settings");
    lang = settings.lang || lang; theme = settings.theme || theme;
  }
  document.documentElement.dataset.theme = theme;
  $("themeSel").value = theme;
  applyI18n(); armAutoRefresh();
}
async function persist(){
  settings.lang = lang; settings.theme = theme;
  localStorage.setItem("ors-lang", lang); localStorage.setItem("ors-theme", theme);
  if(!DEMO) await invoke("save_settings", { settings });
}
function armAutoRefresh(){
  if(autoTimer) clearInterval(autoTimer);
  autoTimer = null;
  if(settings?.auto_refresh && !DEMO){
    autoTimer = setInterval(()=>rebuild(true), Math.max(1,settings.refresh_minutes)*60000);
  }
}

async function refreshIndexInfo(){
  if(DEMO){
    $("indexInfo").textContent = `${t("indexOf")}: 1,284,392 ${t("files")} · 84 MB / 1024 MB · RSS 132 MB · ${t("updated")} 2026-12-22 21:30`;
    return;
  }
  const s = await invoke("index_status");
  $("indexInfo").textContent = s.has_index
    ? `${t("indexOf")}: ${s.files.toLocaleString()} ${t("files")} · ${(s.memory_mb||0).toFixed(0)} MB / ${s.memory_limit_mb||1024} MB · RSS ${(s.rss_mb||0).toFixed(0)} MB · ${t("updated")} ${fmtDate(s.built_at)} · ${t("skipped")} ${s.skipped_dirs}` +
      (s.truncated ? ` · ⚠ ${t("partial")}` : "")
    : t("noIndex");
  if(s.truncated && s.limit_reason) status("⚠ " + s.limit_reason);
}

async function rebuild(silent){
  const btn = $("rebuildBtn");
  btn.disabled = true; btn.classList.add("spin");
  if(!silent) status(t("indexing"));
  const prog = OMAProgress.start(t("indexing"),
    { current: (settings?.roots || []).join("\n"), background: !!silent });
  try{
    if(DEMO){ await new Promise(r=>setTimeout(r,600)); }
    else await invoke("rebuild_index");
    await refreshIndexInfo();
    prog.done($("indexInfo").textContent);
    runSearch();
  }catch(e){ status(String(e)); prog.error(String(e)); }
  btn.disabled = false; btn.classList.remove("spin");
}

let searchSeq = 0;
function renderRows(){
  const nb = $("nameBody"); nb.innerHTML = "";
  const frag = document.createDocumentFragment();
  for(const e of (lastName?.items || []).slice(0, shownName)){
    const tr = document.createElement("tr"); tr.dataset.path = e.path;
    const cells = [(e.is_dir?"📁 ":"")+e.name, e.dir, fmtSize(e.size), fmtDate(e.modified)];
    cells.forEach((c,i)=>{ const td=document.createElement("td"); td.textContent=c;
      if(i===1) td.className="path"; if(i===2) td.className="num"; tr.appendChild(td); });
    frag.appendChild(tr);
  }
  nb.appendChild(frag);
  const sb = $("srcBody"); sb.innerHTML = "";
  const frag2 = document.createDocumentFragment();
  for(const h of (lastSrc?.items || []).slice(0, shownSrc)){
    const tr = document.createElement("tr"); tr.dataset.path = h.path;
    [h.path, String(h.line), h.text].forEach((c,i)=>{
      const td=document.createElement("td"); td.textContent=c;
      td.className = i===0?"path":i===1?"num":"text"; tr.appendChild(td); });
    frag2.appendChild(tr);
  }
  sb.appendChild(frag2);
  $("nameHead").textContent = mode==="source" ? "" :
    `${t("nameGroup")} · ${(lastName?.total||0).toLocaleString()} ${t("objects")}`;
  $("srcHead").textContent = mode==="name" ? "" :
    `${t("srcGroup")} · ${(lastSrc?.total||0).toLocaleString()} ${t("hits")}`;
  $("nameTable").parentElement.style.display = mode==="source" ? "none" : "";
  $("srcTable").parentElement.style.display = mode==="name" ? "none" : "";
  const mn = $("moreName"), ms = $("moreSrc");
  mn.hidden = !(lastName && lastName.items.length > shownName);
  ms.hidden = !(lastSrc && lastSrc.items.length > shownSrc);
  mn.textContent = `${t("more")} (${shownName}/${lastName?.items.length||0})`;
  ms.textContent = `${t("more")} (${shownSrc}/${lastSrc?.items.length||0})`;
}
async function runSearch(){
  const seq = ++searchSeq;
  const q = $("query").value;
  let searchProg = null;
  const searchTimer = setTimeout(() => {
    if (seq === searchSeq)
      searchProg = OMAProgress.start(t("searching"), { current: q, background: true });
  }, 800);
  shownName = 200; shownSrc = 200;
  let res;
  if(DEMO){
    const toks = q.toLowerCase().split(/\s+/).filter(Boolean);
    const items = DEMO_ENTRIES.filter(e =>
      toks.every(tok => tok.startsWith("ext:")
        ? e.name.toLowerCase().endsWith("."+tok.slice(4))
        : (e.name+" "+e.path).toLowerCase().includes(tok)));
    const hits = [
      {path:"/home/z/bufflo/src/omarealsearch/src/main.rs",line:2,text:'println!("HelloSearch");'},
      {path:"/home/z/bufflo/src/omarealsearch/crates/core/src/lib.rs",line:118,text:"pub fn search_name(idx: &Index, query: &str)"},
      {path:"/home/z/bufflo/src/omarealsearch/src/app.js",line:64,text:"async function runSearch(){"},
    ].filter(h => !q || h.text.toLowerCase().includes(q.toLowerCase()) || q.length<3);
    res = { name:{items,total:items.length,elapsed_ms:2,truncated:false},
            content:{items:mode==="name"?[]:hits,total:mode==="name"?0:hits.length,elapsed_ms:18,truncated:false},
            elapsed_ms:20 };
    if(mode==="source") res.name = {items:[],total:0,elapsed_ms:0,truncated:false};
  } else {
    try{
      res = await invoke("search_all", { query:q, mode, sort:sortKey, desc:sortDesc,
        exts: $("srcExts").value.split(/[,\s]+/).filter(Boolean),
        caseSensitive: $("srcCase").checked, useRegex: $("srcRegex").checked });
    }catch(e){ clearTimeout(searchTimer); if(searchProg) searchProg.error(String(e));
      status(String(e)); return; }
  }
  clearTimeout(searchTimer);
  if(seq !== searchSeq){ if(searchProg) searchProg.hide(); return; }
  lastName = res.name; lastSrc = res.content;
  renderRows();
  status(`${t("nameGroup")} ${res.name.total.toLocaleString()} · ${t("srcGroup")} ${res.content.total.toLocaleString()} · ${res.elapsed_ms}${t("inMs")}`);
  if(searchProg) searchProg.done($("statusText").textContent);
}
function esc(s){ return String(s).replace(/[&<>"']/g, c =>
  ({"&":"&amp;","<":"&lt;",">":"&gt;",'"':"&quot;","'":"&#39;"}[c])); }

function wire(){
  const ts = $("themeSel");
  for(const name of THEMES){
    const o = document.createElement("option"); o.value = name; o.textContent = name;
    ts.appendChild(o);
  }
  ts.onchange = ()=>{ theme = ts.value; document.documentElement.dataset.theme = theme; persist(); };
  $("langSel").onchange = (e)=>{ lang = e.target.value; applyI18n(); persist(); refreshIndexInfo(); };
  document.querySelectorAll("#modeTabs .tab").forEach(b=>{
    b.onclick = ()=>{ mode = b.dataset.mode;
      document.querySelectorAll("#modeTabs .tab").forEach(x=>x.classList.toggle("active", x===b));
      runSearch(); $("query").focus(); };
  });
  $("rebuildBtn").onclick = ()=>rebuild(false);
  let deb = null;
  // 150ms debounce: content search is heavier than name search.
  $("query").addEventListener("input", ()=>{ clearTimeout(deb); deb = setTimeout(runSearch, 150); });
  $("query").addEventListener("keydown", e=>{ if(e.key==="Enter"){ clearTimeout(deb); runSearch(); } });
  $("goBtn").onclick = runSearch;
  $("moreName").onclick = ()=>{ shownName += 200; renderRows(); };
  $("moreSrc").onclick = ()=>{ shownSrc += 200; renderRows(); };
  document.querySelectorAll("#nameTable th").forEach(th=>{
    th.onclick = ()=>{
      if(sortKey === th.dataset.sort) sortDesc = !sortDesc;
      else { sortKey = th.dataset.sort; sortDesc = false; }
      runSearch();
    };
  });
  for(const tb of [$("nameBody"), $("srcBody")]){
    tb.addEventListener("dblclick", e=>{
      const tr = e.target.closest("tr"); if(!tr) return;
      if(!DEMO) invoke("open_path", { path: tr.dataset.path }).catch(err=>status(String(err)));
    });
    tb.addEventListener("click", e=>{
      const tr = e.target.closest("tr"); if(!tr) return;
      tb.querySelectorAll("tr.sel").forEach(x=>x.classList.remove("sel"));
      tr.classList.add("sel");
    });
    tb.addEventListener("contextmenu", e=>{
      const tr = e.target.closest("tr"); if(!tr) return;
      e.preventDefault(); ctxPath = tr.dataset.path;
      const m = $("ctxMenu"); m.hidden = false;
      m.style.left = Math.min(e.clientX, innerWidth-180)+"px";
      m.style.top = Math.min(e.clientY, innerHeight-140)+"px";
    });
  }
  document.addEventListener("click", ()=>{ $("ctxMenu").hidden = true; });
  $("ctxMenu").addEventListener("click", async e=>{
    const act = e.target.dataset.act; if(!act || !ctxPath) return;
    if(act === "copy"){
      try{ await navigator.clipboard.writeText(ctxPath); status(t("copied")+": "+ctxPath); }
      catch(_){ status(ctxPath); }
    } else if(!DEMO){
      invoke(act === "open" ? "open_path" : "open_folder", { path: ctxPath })
        .catch(err=>status(String(err)));
    }
  });
  $("settingsBtn").onclick = ()=>{
    $("setRoots").value = settings.roots.join("\n");
    $("setExcludes").value = settings.excludes.join(", ");
    $("setAuto").checked = !!settings.auto_refresh;
    $("setMinutes").value = settings.refresh_minutes || 30;
    $("setMemLimit").value = settings.memory_limit_mb || 1024;
    $("setMaxEntries").value = settings.max_entries || 2000000;
    $("setMaxContentKb").value = settings.max_content_file_kb || 1024;
    $("settingsDlg").showModal();
  };
  $("setCancel").onclick = ()=>$("settingsDlg").close();
  $("setSave").onclick = async ()=>{
    settings.roots = $("setRoots").value.split("\n").map(s=>s.trim()).filter(Boolean);
    settings.excludes = $("setExcludes").value.split(",").map(s=>s.trim()).filter(Boolean);
    settings.auto_refresh = $("setAuto").checked;
    settings.refresh_minutes = Math.max(1, parseInt($("setMinutes").value)||30);
    settings.memory_limit_mb = Math.min(16384, Math.max(64, parseInt($("setMemLimit").value)||1024));
    settings.max_entries = Math.min(20000000, Math.max(10000, parseInt($("setMaxEntries").value)||2000000));
    settings.max_content_file_kb = Math.min(16384, Math.max(16, parseInt($("setMaxContentKb").value)||1024));
    await persist(); armAutoRefresh();
    $("settingsDlg").close();
  };
  document.addEventListener("keydown", e=>{
    if(e.key === "F3"){ e.preventDefault(); $("query").focus(); $("query").select(); }
    if(e.key === "Escape") $("ctxMenu").hidden = true;
  });
}

(async ()=>{
  wire();
  await loadSettings();
  if(DEMO) $("demoBadge").hidden = false;
  await refreshIndexInfo();
  if(!DEMO){
    try{
      const iq = await invoke("initial_query");
      if(iq && iq.query){
        $("query").value = iq.query;
        if(iq.source){ mode = "source";
          document.querySelectorAll("#modeTabs .tab").forEach(x=>
            x.classList.toggle("active", x.dataset.mode==="source")); }
      }
    }catch(_){}
  }
  runSearch(); $("query").focus();
})();
