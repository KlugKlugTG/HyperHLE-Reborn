// HyperHLE-Reborn web demo: loads the WebAssembly emulator, stores the
// player's .ipa files in IndexedDB and runs them locally. Nothing is uploaded.
"use strict";

const APPS_DIR = "/apps";
const SAVE_DIR = "/touchHLE_sandbox";
const DB_NAME = "hyperhle-web";
const AUTO_KEY = "hyperhle-auto";

const canvas = document.getElementById("canvas");
const stage = document.getElementById("stage");
const stageIdle = document.getElementById("stageIdle");
const stageStatus = document.getElementById("stageStatus");
const dropzone = document.getElementById("dropzone");
const appList = document.getElementById("appList");
const appsFoot = document.getElementById("appsFoot");
const fileInput = document.getElementById("fileInput");
const addBtn = document.getElementById("addBtn");
const forgetAllBtn = document.getElementById("forgetAll");
const restartBtn = document.getElementById("restartBtn");
const fullscreenBtn = document.getElementById("fullscreenBtn");

// --- logging -------------------------------------------------------------
const logLines = (window.touchhleLog = []);
let lastEngineActivity = 0;

function log(text) {
  lastEngineActivity = Date.now();
  logLines.push(text);
  // Keep a long tail: a guest that misbehaves can produce thousands of
  // identical diagnostics in a couple of seconds, and the interesting ones
  // are at the start.
  if (logLines.length > 12000) logLines.splice(0, 3000);
  console.log(text);
}

function setStatus(text) {
  stageStatus.textContent = text;
  stageStatus.classList.toggle("visible", !!text);
}

// --- IPA storage (IndexedDB) ---------------------------------------------
function withStore(mode, action) {
  return new Promise((resolve, reject) => {
    const open = indexedDB.open(DB_NAME, 1);
    open.onupgradeneeded = () => {
      const store = open.result.createObjectStore("ipas");
      store.createIndex("added", "added");
    };
    open.onerror = () => reject(open.error);
    open.onsuccess = () => {
      const db = open.result;
      const request = action(db.transaction("ipas", mode).objectStore("ipas"));
      request.onsuccess = () => resolve(request.result);
      request.onerror = () => reject(request.error);
      request.transaction.oncomplete = () => db.close();
    };
  });
}
const listIpas = () => withStore("readonly", (s) => s.getAllKeys())
  .then(async (keys) => {
    const items = [];
    for (const key of keys) {
      const meta = await withStore("readonly", (s) => s.get(key));
      items.push({ name: key, size: meta ? meta.size : 0, added: meta ? meta.added : 0 });
    }
    items.sort((a, b) => a.added - b.added);
    return items;
  });
const getIpaData = (name) => withStore("readonly", (s) => s.get(name));
const putIpa = (name, data) => withStore("readwrite", (s) => s.put({ data, size: data.length, added: Date.now() }, name));
const deleteIpa = (name) => withStore("readwrite", (s) => s.delete(name));
const clearIpas = () => withStore("readwrite", (s) => s.clear());

// If the emulator stops producing output while an app is running, say so
// instead of leaving the screen silently frozen.
setInterval(() => {
  if (!lastEngineActivity || !runningName) return;
  const idle = Date.now() - lastEngineActivity;
  if (idle > 8000 && idle < 10000) {
    console.log(`[demo] no emulator output for ${Math.round(idle / 1000)}s`);
  }
}, 2000);

// A failure inside the emulator used to leave the screen silently frozen;
// surface it instead.
addEventListener("error", (event) => {
  log("ERROR: " + describeThrowable(event.error, event.message));
  setStatus("The emulator stopped: " + (event.message || "unknown error"));
});

// A Rust panic in the wasm build arrives as a WebAssembly.Exception, whose
// default string form is just "[object WebAssembly.Exception]".
function describeThrowable(error, fallback) {
  if (!error) return fallback || "unknown error";
  if (typeof WebAssembly !== "undefined" && error instanceof WebAssembly.Exception) {
    let detail = "wasm exception";
    try {
      if (error.stack) detail += "\n" + error.stack;
    } catch (_) {}
    return detail;
  }
  return error.stack || error.message || String(error);
}
addEventListener("unhandledrejection", (event) => {
  log("ERROR: " + describeThrowable(event.reason));
});

// --- module boot ---------------------------------------------------------
let module = null;
let booted = false;
let runningName = null;

function safeName(name) {
  return "app_" + String([...name].map(c => /[A-Za-z0-9._-]/.test(c) ? c : "_").join(""));
}

async function bootModule() {
  setStatus("Loading engine…");
  module = await createHyperHLE({
    canvas,
    // 1796837348 is replaced with a timestamp at deploy time, so a cached
    // wasm/data pair can never outlive the page that asked for it.
    locateFile: (file) => `dist/${file}?v=1796837348`,
    print: log,
    printErr: log,
    // Old MPEG-4 Part 2 movies can't be decoded by browsers; resolving with
    // nothing makes the emulator skip them after a moment.
    touchhleMovieUrl: () => Promise.resolve(null),
    // emcc reports its own progress ("Downloading data... 12.3 MB") here.
    setStatus: (text) => { if (text) setStatus(text); },
    onAbort: (reason) => {
      setStatus(`The emulator stopped: ${reason}. Reload the page to restart.`);
      log("ABORT: " + reason);
    },
  });
  // ?noaudio=1 asks the emulator for no audio device. Some apps block or
  // crash in their own audio setup on the web; this shows whether the rest
  // of the app runs without it.
  if (new URLSearchParams(location.search).get("noaudio")) module.noAudio = true;
  module.FS.mkdir(SAVE_DIR);
  module.FS.mount(module.IDBFS, {}, SAVE_DIR);
  await syncfs(module, true);
  module.FS.mkdir(APPS_DIR);
  booted = true;
  setStatus("");
  await refreshList();
  // Auto-run flow used by Restart and ?autostart.
  const auto = new URLSearchParams(location.search).get("autostart") ||
    sessionStorage.getItem(AUTO_KEY) || "";
  sessionStorage.removeItem(AUTO_KEY);
  if (auto) {
    const data = await getIpaData(auto).catch(() => null);
    if (data && data.data) runApp(auto, data.data, true);
  }
}

function syncfs(mod, populate) {
  return new Promise((resolve, reject) =>
    mod.FS.syncfs(populate, (err) => (err ? reject(err) : resolve())));
}

// Writes saves to IndexedDB, skipping a sync if one is still running.
function makePersister(mod) {
  let busy = false;
  return () => {
    if (busy) return;
    busy = true;
    syncfs(mod, false)
      .catch((err) => console.error("Saving failed:", err))
      .finally(() => (busy = false));
  };
}

// --- running -------------------------------------------------------------
function runApp(name, data, auto) {
  if (!booted) return;
  runningName = name;
  const fsPath = `${APPS_DIR}/${safeName(name)}`;
  try {
    module.FS.writeFile(fsPath, data);
  } catch (err) {
    setStatus(`Couldn't load ${name}: ${err.message}`);
    log(String(err));
    return;
  }
  stageIdle.classList.add("hidden");
  canvas.classList.remove("hidden");
  setStatus(auto ? "Starting…" : "");
  const persist = makePersister(module);
  setInterval(persist, 5000);
  addEventListener("pagehide", persist);
  // Slight delay lets the canvas resize before the app grabs the window.
  setTimeout(() => {
    // Emscripten's callMain() makes argv[0] the program name itself, so the
    // list below is main()'s argv[1..] -- just the bundle to run. Extra
    // emulator options can be added for debugging with ?args=--print-fps.
    const params = new URLSearchParams(location.search);
    const extra = (params.get("args") || "").split(/\s+/).filter(Boolean);
    if (params.get("fps")) extra.push("--print-fps");
    module.callMain([fsPath, ...extra]);
    setStatus("");
  }, 50);
  restartBtn.hidden = false;
  fullscreenBtn.hidden = false;
  layoutStage();
}

// --- app list UI ----------------------------------------------------------
async function refreshList() {
  let items = [];
  try { items = await listIpas(); } catch (err) { log("IndexedDB: " + err); }
  appList.innerHTML = "";
  appList.hidden = items.length === 0;
  appsFoot.hidden = items.length === 0;
  dropzone.classList.toggle("compact", items.length > 0);
  for (const item of items) {
    const li = document.createElement("li");
    const name = document.createElement("span");
    name.className = "app-name";
    name.textContent = item.name;
    const size = document.createElement("span");
    size.className = "app-size";
    size.textContent = item.size ? `${(item.size / 1048576).toFixed(1)} MB` : "";
    const run = document.createElement("button");
    run.className = "btn btn-small btn-primary";
    run.type = "button";
    run.textContent = "Run";
    run.disabled = !module;
    run.onclick = async () => {
      const rec = await getIpaData(item.name).catch(() => null);
      if (rec && rec.data) runApp(item.name, new Uint8Array(rec.data), false);
    };
    const del = document.createElement("button");
    del.className = "icon-btn";
    del.type = "button";
    del.title = "Remove";
    del.setAttribute("aria-label", `Remove ${item.name}`);
    del.textContent = "✕";
    del.onclick = async () => { await deleteIpa(item.name).catch(() => {}); await refreshList(); };
    li.append(name, size, run, del);
    appList.append(li);
  }
}

async function addFiles(files) {
  let added = 0;
  for (const file of files) {
    if (!/\.ipa$/i.test(file.name)) {
      setStatus(`${file.name} is not an .ipa file.`);
      continue;
    }
    const data = new Uint8Array(await file.arrayBuffer());
    if (data[0] !== 0x50 || data[1] !== 0x4b || data[2] !== 3 || data[3] !== 4) {
      setStatus(`${file.name} doesn't look like an .ipa (zip) file.`);
      continue;
    }
    try {
      await putIpa(file.name, data);
      added++;
    } catch (err) {
      log("Couldn't store file: " + err);
      setStatus(`Couldn't store ${file.name} (too large for this browser?).`);
    }
  }
  if (added) setStatus(`Added ${added} app${added > 1 ? "s" : ""}.`);
  await refreshList();
}

addBtn.addEventListener("click", () => fileInput.click());
dropzone.addEventListener("click", () => fileInput.click());
fileInput.addEventListener("change", async () => {
  await addFiles([...fileInput.files]);
  fileInput.value = "";
});
for (const eventName of ["dragover", "dragenter"]) {
  dropzone.addEventListener(eventName, (e) => { e.preventDefault(); dropzone.classList.add("drag"); });
}
for (const eventName of ["dragleave", "drop"]) {
  dropzone.addEventListener(eventName, (e) => { e.preventDefault(); dropzone.classList.remove("drag"); });
}
dropzone.addEventListener("drop", (e) => addFiles([...e.dataTransfer.files]));
forgetAllBtn.addEventListener("click", async () => {
  await clearIpas().catch(() => {});
  await refreshList();
});
// --- stage sizing ---------------------------------------------------------
function layoutStage() {
  // The canvas keeps its intrinsic (framebuffer) size and CSS caps it to the
  // stage with max-width/max-height, so nothing needs to be recomputed here.
  // Do NOT write CSS width/height: the SDL layer copies the CSS size back into
  // the canvas bitmap, and the framebuffer shrinks on every layout pass.
  const scale = (canvas.clientWidth * devicePixelRatio) / (canvas.width || 1);
  stage.classList.toggle("smooth", Math.abs(scale - Math.round(scale)) > 0.02);
}
fullscreenBtn.addEventListener("click", async () => {
  if (document.fullscreenElement) await document.exitFullscreen().catch(() => {});
  else await stage.requestFullscreen().catch(() => {});
  canvas.focus();
});
document.addEventListener("fullscreenchange", layoutStage);
addEventListener("resize", layoutStage);

// Track the emulator resizing its canvas (portrait vs landscape apps).
let lastW = 0, lastH = 0;
setInterval(() => {
  if (canvas.width !== lastW || canvas.height !== lastH) {
    lastW = canvas.width; lastH = canvas.height;
    layoutStage();
  }
}, 400);

restartBtn.addEventListener("click", () => {
  const params = new URLSearchParams(location.search);
  if (runningName) params.set("autostart", runningName);
  location.href = `${location.pathname}?${params}`;
});

// --- go -------------------------------------------------------------------
bootModule().catch((err) => {
  console.error(err);
  log(String(err));
  setStatus(`Couldn't start the engine: ${err.message}`);
});
