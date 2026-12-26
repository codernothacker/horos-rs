"use strict";
// The pages of the web server. All text from the library is put in as text, never as HTML.

const $ = (id) => document.getElementById(id);
const PROOF = "viewer-proof";

// The second secret of the session. It is for this tab only, and other pages cannot read it.
let proof = sessionStorage.getItem(PROOF) || "";
let account = null;

class Refused extends Error {
  constructor(status, text) { super(text); this.status = status; }
}

// For a moment the server can have too much to do. It is asked again for what changes nothing
// there, less often each time, and not for ever.
const TRIES = 5;
const pause = (time, signal) => new Promise((done, refused) => {
  const over = () => { clearTimeout(timer); refused(new DOMException("", "AbortError")); };
  const timer = setTimeout(() => { signal?.removeEventListener("abort", over); done(); }, time);
  if (signal?.aborted) over();
  else signal?.addEventListener("abort", over, { once: true });
});

async function ask(path, more = {}) {
  const own = proof;
  for (let turn = 1; ; turn++) {
    try {
      return await askOnce(path, more);
    } catch (e) {
      const again = e.status === 503 && more.body === undefined && turn < TRIES;
      if (!again) throw e;
      await pause(300 * 2 ** (turn - 1) * (1 + Math.random() / 2), more.signal);
      if (proof !== own) throw e;
    }
  }
}

async function askOnce(path, more) {
  let answer;
  try {
    answer = await fetch(path, {
      method: more.body === undefined ? "GET" : "POST",
      headers: {
        ...(proof ? { "X-Viewer-Proof": proof } : {}),
        ...(more.body === undefined ? {} : { "Content-Type": "application/json" }),
      },
      body: more.body === undefined ? undefined : JSON.stringify(more.body),
      signal: more.signal,
      credentials: "same-origin",
      cache: "no-store",
      redirect: "error",
    });
  } catch (e) {
    if (e.name === "AbortError") throw e;
    throw new Refused(0, "The server does not answer.");
  }
  if (!answer.ok) {
    let text = "This did not work.";
    try { text = (await answer.json()).error || text; } catch { /* no text */ }
    if (answer.status === 429) {
      const wait = Number(answer.headers.get("Retry-After")) || 1;
      text = `Too many attempts. Try again in ${wait < 90 ? wait + " s" : Math.ceil(wait / 60) + " min"}.`;
    }
    if (answer.status === 401 && path !== "/api/login" && proof) loggedOut("Please log in again.");
    throw new Refused(answer.status, text);
  }
  answered = Date.now();
  return answer;
}

const read = async (path, more) => (await ask(path, more)).json();

function show(page) {
  for (const id of ["login", "list", "viewer"]) $(id).hidden = id !== page;
}

function element(kind, text, name) {
  const out = document.createElement(kind);
  if (text !== undefined) out.textContent = text;
  if (name) out.className = name;
  return out;
}

const day = (d) => d.length === 8 ? `${d.slice(0, 4)}-${d.slice(4, 6)}-${d.slice(6)}` : d;
const time = (t) => t.length >= 4 ? `${t.slice(0, 2)}:${t.slice(2, 4)}` : "";

// Log-in

// Nothing of a patient stays on the screen when the session is over, also when nobody is there
// and no request tells it. In milliseconds, as the clock says, which goes on while a computer sleeps.
let answered = 0;
let active = 0;
let end = 0;

function begun() {
  answered = active = Date.now();
  end = active + account.ends[1] * 1000;
}

async function watch() {
  if (!account) return;
  const now = Date.now();
  if (now >= end || now - Math.min(answered, active) >= account.ends[0] * 1000) {
    const own = proof;
    loggedOut("Please log in again. The last session has ended.");
    // Playing may have kept it on the server.
    fetch("/api/logout", {
      method: "POST", headers: { "X-Viewer-Proof": own, "Content-Type": "application/json" }, body: "{}",
      credentials: "same-origin", cache: "no-store", redirect: "error",
    }).catch(() => { /* it ends by itself */ });
  } else if (active > answered && now - answered > 5 * 60000) {
    // Somebody works with images that are here already.
    try { await ask("/api/session"); } catch { /* the next time, or it is over */ }
  }
}
setInterval(watch, 15000);
for (const event of ["visibilitychange", "resume"]) document.addEventListener(event, watch);
for (const event of ["pageshow", "focus"]) window.addEventListener(event, watch);
for (const event of ["pointerdown", "pointermove", "wheel", "keydown"]) {
  document.addEventListener(event, async () => {
    // First, or coming back after an hour would look like never having been away.
    if (Date.now() - active > 60000) await watch();
    active = Date.now();
  }, { passive: true, capture: true });
}

function loggedOut(text) {
  searching++;
  proof = "";
  account = null;
  sessionStorage.removeItem(PROOF);
  closeStudy();
  // At once: a page in the background does not draw.
  paint();
  [paper.width, painted] = [0, ""];
  stopAdding();
  $("adding").hidden = true;
  $("search").reset();
  $("rows").replaceChildren();
  $("list-note").textContent = "";
  $("who").textContent = "";
  $("password").value = "";
  $("login-error").textContent = text || "";
  show("login");
  $("name").focus();
}

$("login-form").addEventListener("submit", async (event) => {
  event.preventDefault();
  const button = event.target.querySelector("button");
  button.disabled = true;
  $("login-error").textContent = "";
  try {
    const body = { name: $("name").value, password: $("password").value };
    account = await read("/api/login", { body });
    begun();
    proof = account.proof;
    sessionStorage.setItem(PROOF, proof);
    $("password").value = "";
    await openList();
  } catch (e) {
    $("login-error").textContent = e.message;
    $("password").select();
  } finally {
    button.disabled = false;
  }
});

$("logout").addEventListener("click", async () => {
  try { await ask("/api/logout", { body: {} }); } catch { /* it ends by itself */ }
  loggedOut();
});

// Files for the library, one with each request

let adding = null;

function stopAdding() {
  adding?.abort();
  adding = null;
}

async function store(file, signal) {
  for (let turn = 1; ; turn++) {
    let answer;
    try {
      answer = await fetch("/api/upload", {
        method: "POST", headers: { "X-Viewer-Proof": proof, "Content-Type": "application/dicom" }, body: file,
        signal, credentials: "same-origin", cache: "no-store", redirect: "error",
      });
    } catch (e) {
      if (signal.aborted) throw e;
      throw new Refused(0, "the server does not answer, or the file cannot be read");
    }
    active = Date.now();
    if (answer.ok) { answered = active; return (await answer.json()).stored; }
    if (answer.status === 401) loggedOut("Please log in again.");
    if (answer.status === 503 && turn < TRIES) { await pause(1000 * turn, signal); continue; }
    let text = "error " + answer.status;
    try { text = (await answer.json()).error || text; } catch { /* no text */ }
    throw new Refused(answer.status, text);
  }
}

const many = (n) => n === 1 ? "1 file" : `${n} files`;

async function add(files) {
  if (!files.length || !account?.upload || adding) return;
  const own = adding = new AbortController();
  const [counts, refused] = [{ new: 0, known: 0 }, new Map()];
  $("adding").hidden = $("adding-bar").hidden = $("adding-stop").hidden = false;
  $("add").disabled = true;
  $("adding-bar").max = files.length;
  let [done, end] = [0, ""];
  for (const file of files) {
    $("adding-bar").value = done;
    $("adding-text").textContent = `Storing file ${done + 1} of ${files.length}`;
    try {
      counts[await store(file, own.signal)]++;
    } catch (e) {
      if (own.signal.aborted) { end = "Stopped."; break; }
      refused.set(e.message, (refused.get(e.message) || 0) + 1);
      // These are not about this file.
      if ([0, 401, 507].includes(e.status)) { end = "The rest was not tried."; break; }
    }
    done++;
  }
  $("add").disabled = false;
  if (adding !== own && !account) return;
  adding = null;
  $("adding-bar").hidden = $("adding-stop").hidden = true;
  const stored = counts.new + counts.known;
  const lines = [`${many(stored)} stored.`];
  if (counts.known) lines.push(`In the library already: ${counts.known} of them.`);
  for (const [why, n] of refused) lines.push(`${many(n)} not stored: ${why}.`);
  if (end) lines.push(end);
  if (stored && !account.all) {
    lines.push("New studies are shown here after somebody at the library has shared them with you.");
  }
  $("adding-text").textContent = lines.join("\n");
  await search(false);
}

$("add").addEventListener("click", () => $("files").click());
$("files").addEventListener("change", async () => {
  const files = [...$("files").files];
  $("files").value = "";
  await add(files);
});
$("adding-stop").addEventListener("click", stopAdding);
for (const event of ["dragover", "dragleave", "drop"]) {
  document.addEventListener(event, (e) => {
    // Without this the browser would open the file instead of the page.
    e.preventDefault();
    const here = !$("list").hidden && account?.upload && !adding;
    if (event === "dragover") e.dataTransfer.dropEffect = here ? "copy" : "none";
    $("list").classList.toggle("drop", event === "dragover" && !!here);
    if (event === "drop" && here) add([...e.dataTransfer.files]);
  });
}

// List of studies

let offset = 0;
let searching = 0;

async function openList() {
  $("who").textContent = account.name;
  $("download").hidden = !account.files;
  $("add").hidden = !account.upload;
  show("list");
  await search(false);
}

async function search(more) {
  const own = ++searching;
  if (!more) offset = 0;
  const plain = (id) => $(id).value.replaceAll("-", "");
  const conditions = new URLSearchParams({
    text: $("text").value, modality: $("modality").value, offset: String(offset),
    from: plain("from"), to: plain("to"),
  });
  $("list-note").textContent = more ? "" : "Searching…";
  try {
    const found = await read("/api/studies?" + conditions);
    if (own !== searching) return;
    if (!more) $("rows").replaceChildren();
    $("rows").append(...found.studies.map(row));
    offset += found.studies.length;
    $("more").hidden = !found.more;
    $("list-note").textContent = offset ? "" : "No studies were found.";
  } catch (e) {
    if (own === searching) $("list-note").textContent = e.message;
  }
}

function row(study) {
  const out = element("tr");
  out.tabIndex = 0;
  const cells = [
    study.patient || "(no name)", study.patient_id, day(study.birth_date), study.description,
    `${day(study.date)} ${time(study.time)}`, study.modalities.join(", "),
  ];
  out.append(...cells.map((c) => element("td", c)), element("td", String(study.images), "number"));
  out.addEventListener("click", () => openStudy(study.id));
  out.addEventListener("keydown", (e) => { if (e.key === "Enter") openStudy(study.id); });
  return out;
}

$("search").addEventListener("submit", (e) => { e.preventDefault(); search(false); });
$("more").addEventListener("click", () => search(true));

// Viewer

const MOST_KEPT = 400 << 20;
let study = null;
let series = null;
let index = 0;
let tool = "window";
let view = null;
let kept = new Map();
let keptBytes = 0;
let waiting = new Map();
let failed = new Set();
let playing = 0;
let pictures = [];

function closeStudy() {
  stop();
  for (const one of waiting.values()) one.abort();
  for (const url of pictures) URL.revokeObjectURL(url);
  [study, series, view, pictures] = [null, null, null, []];
  kept.clear();
  waiting.clear();
  failed.clear();
  keptBytes = 0;
  $("series").replaceChildren();
  $("about").textContent = "";
  $("stage-note").textContent = "";
  for (const id of ["top-left", "top-right", "bottom-left", "bottom-right", "side-left", "side-right", "side-top", "side-bottom"]) $(id).textContent = "";
  draw();
}

async function openStudy(id) {
  let found;
  const own = account;
  try {
    found = await read(`/api/studies/${id}`);
  } catch (e) {
    $("list-note").textContent = e.message;
    return;
  }
  if (!account || account !== own) return;
  closeStudy();
  study = found.study;
  show("viewer");
  $("about").textContent = [study.patient || "(no name)", study.description, day(study.date)].filter(Boolean).join(" · ");
  $("series").append(...found.series.map(seriesButton));
  const first = found.series.find((s) => s.frames > 0);
  if (first) openSeries(first);
  else $("stage-note").textContent = "This study has no images that can be shown here.";
  $("stage").focus();
}

function seriesButton(s) {
  const out = element("button");
  out.type = "button";
  const image = element("img", undefined, "picture");
  image.alt = "";
  const count = s.frames ? `${s.frames} image${s.frames === 1 ? "" : "s"}` : "no images";
  out.append(image, element("span", s.description || `Series ${s.number ?? ""}`), element("span", `${s.modality} · ${count}`, "small"));
  out.disabled = !s.frames;
  out.dataset.id = s.id;
  out.addEventListener("click", () => openSeries(s));
  const own = study;
  if (s.frames) {
    ask(`/api/studies/${study.id}/series/${s.id}/picture`).then((a) => a.blob()).then((blob) => {
      if (study !== own) return;
      const url = URL.createObjectURL(blob);
      pictures.push(url);
      image.src = url;
    }).catch(() => { /* it stays black */ });
  }
  return out;
}

function openSeries(s) {
  stop();
  for (const one of waiting.values()) one.abort();
  waiting.clear();
  series = s;
  view = null;
  $("stage-note").textContent = "";
  for (const b of $("series").children) b.setAttribute("aria-current", String(Number(b.dataset.id) === s.id));
  $("play").disabled = s.frames < 2;
  go(Math.floor(s.frames / 2));
}

const key = (i) => `${series.id}/${i}`;

function parse(buffer) {
  const data = new DataView(buffer);
  if (buffer.byteLength < 52 || data.getUint32(0) !== 0x48574631) throw new Error("This is not an image.");
  const real = (at) => data.getFloat32(at, true);
  const image = {
    width: data.getUint32(4, true), height: data.getUint32(8, true),
    colour: data.getUint8(12) === 1, method: data.getUint8(13), inverted: data.getUint8(14) === 1,
    lossy: (data.getUint8(15) & 1) !== 0, noShutter: (data.getUint8(15) & 8) !== 0,
    slope: real(16), intercept: real(20), center: real(24), span: real(28), aspect: real(32) || 1, rate: real(36),
    sides: [40, 43, 46, 49].map((at) => String.fromCharCode(...new Uint8Array(buffer, at, 3)).replaceAll("\0", "")),
    bytes: buffer.byteLength,
  };
  const count = image.width * image.height;
  const size = count * (image.colour ? 3 : 2);
  const covered = (data.getUint8(15) & 4) !== 0 ? Math.ceil(count / 8) : 0;
  if (buffer.byteLength !== 52 + size + (covered && covered + 1)) throw new Error("This is not an image.");
  // All browsers run on little-endian computers.
  image.pixels = image.colour ? new Uint8Array(buffer, 52, size) : new Uint16Array(buffer, 52, count);
  if (covered) {
    // A bit for each pixel.
    image.covered = new Uint8Array(buffer, 52 + size, covered);
    image.shade = data.getUint8(52 + size + covered);
  }
  return image;
}

async function load(i) {
  const name = key(i);
  if (kept.has(name) || waiting.has(name) || failed.has(name)) return;
  const own = new AbortController();
  waiting.set(name, own);
  try {
    const answer = await ask(`/api/studies/${study.id}/series/${series.id}/frames/${i}`, { signal: own.signal });
    const image = parse(await answer.arrayBuffer());
    if (own.signal.aborted) return;
    kept.set(name, image);
    keptBytes += image.bytes;
    // The ones that were loaded first go first.
    for (const [old, one] of kept) {
      if (keptBytes <= MOST_KEPT || old === name) break;
      kept.delete(old);
      keptBytes -= one.bytes;
    }
  } catch (e) {
    if (e.name === "AbortError") return;
    failed.add(name);
    if (series && key(index) === name) $("stage-note").textContent = e.message;
  } finally {
    if (waiting.get(name) === own) waiting.delete(name);
    if (series && key(index) === name) draw();
    if (!own.signal.aborted) ahead();
  }
}

// The images next to this one, a few at a time.
function ahead() {
  if (!series) return;
  for (let step = 1; step <= 12 && waiting.size < 4; step++) {
    for (const i of [index + step, index - step]) {
      if (i >= 0 && i < series.frames && waiting.size < 4) load(i);
    }
  }
}

function go(i) {
  if (!series) return;
  index = Math.max(0, Math.min(series.frames - 1, i));
  for (const [name, one] of waiting) {
    const far = Math.abs(Number(name.split("/")[1]) - index) > 16;
    if (far) { one.abort(); waiting.delete(name); }
  }
  // An image that failed is tried again when somebody comes back to it.
  failed.delete(key(index));
  load(index);
  draw();
  ahead();
}

let drawn = false;
function draw() {
  if (drawn) return;
  drawn = true;
  requestAnimationFrame(() => { drawn = false; paint(); });
}

const paper = document.createElement("canvas");
let painted = "";

function table(image) {
  const { method } = image;
  const [c, w] = [view.center, view.span];
  const out = new Uint8ClampedArray(65536);
  for (let v = 0; v < 65536; v++) {
    const x = v * image.slope + image.intercept;
    let y;
    if (method === 0) {
      const span = Math.max(w, 1) - 1;
      y = x <= c - 0.5 - span / 2 ? 0 : x > c - 0.5 + span / 2 ? 1 : (x - (c - 0.5)) / span + 0.5;
    } else if (method === 2) {
      y = 1 / (1 + Math.exp(-4 * (x - c) / w));
    } else {
      y = x <= c - w / 2 ? 0 : x > c + w / 2 ? 1 : (x - c) / w + 0.5;
    }
    out[v] = 255 * (image.inverted ? 1 - y : y);
  }
  return out;
}

function paint() {
  const canvas = $("canvas");
  const box = $("stage").getBoundingClientRect();
  const dots = window.devicePixelRatio || 1;
  const [width, height] = [Math.round(box.width * dots), Math.round(box.height * dots)];
  if (canvas.width !== width || canvas.height !== height) [canvas.width, canvas.height] = [width, height];
  const on = canvas.getContext("2d");
  on.setTransform(1, 0, 0, 1, 0, 0);
  on.clearRect(0, 0, width, height);
  if (!series) return;
  const image = kept.get(key(index));
  if (!image) return texts();
  $("stage-note").textContent = "";
  if (!view) {
    view = { center: image.center, span: image.span, zoom: 1, x: 0, y: 0, moved: false };
    if (image.rate) { $("speed").value = image.rate; showSpeed(); }
  } else if (!view.moved) {
    [view.center, view.span] = [image.center, image.span];
  }
  texts(image);
  const name = [key(index), view.center, view.span].join();
  if (painted !== name) {
    [paper.width, paper.height] = [image.width, image.height];
    const to = paper.getContext("2d");
    const data = to.createImageData(image.width, image.height);
    const rgba = new Uint32Array(data.data.buffer);
    const from = image.pixels;
    if (image.colour) {
      for (let i = 0, j = 0; i < rgba.length; i++, j += 3) {
        rgba[i] = 0xff000000 | from[j + 2] << 16 | from[j + 1] << 8 | from[j];
      }
    } else {
      const grey = table(image);
      for (let i = 0; i < rgba.length; i++) rgba[i] = 0xff000000 | grey[from[i]] * 0x010101;
    }
    if (image.covered) {
      const shade = 0xff000000 | image.shade * 0x010101;
      for (let i = 0; i < rgba.length; i++) if (image.covered[i >> 3] >> (i & 7) & 1) rgba[i] = shade;
    }
    to.putImageData(data, 0, 0);
    painted = name;
  }
  const [w, h] = [image.width, image.height * image.aspect];
  const fit = Math.min(width / w, height / h) * view.zoom;
  on.imageSmoothingEnabled = fit < 4;
  on.imageSmoothingQuality = "high";
  on.drawImage(paper, width / 2 + view.x * dots - w * fit / 2, height / 2 + view.y * dots - h * fit / 2, w * fit, h * fit);
}

const short = (v) => Math.abs(v) >= 100 || Number.isInteger(v) ? v.toFixed(0) : v.toFixed(2);

function texts(image) {
  const lines = (id, all) => { $(id).textContent = all.filter(Boolean).join("\n"); };
  lines("top-left", [study.patient || "(no name)", study.patient_id, `${day(study.birth_date)} ${study.sex}`.trim()]);
  lines("top-right", [study.description, series.description, `${day(study.date)} ${time(study.time)}`.trim()]);
  const state = failed.has(key(index)) ? "" : "Loading…";
  lines("bottom-left", [`Image ${index + 1}/${series.frames}`, image ? "" : state, image && image.lossy ? "Compressed with loss" : ""]);
  ["left", "right", "top", "bottom"].forEach((side, i) => { $(`side-${side}`).textContent = image ? image.sides[i] : ""; });
  let levels = "";
  if (image && !image.colour) levels = image.method === 3 ? "Table of the file" : `W ${short(view.span)}  L ${short(view.center)}`;
  let shutter = "";
  if (image && image.covered) shutter = "Shutter of the file";
  if (image && image.noShutter) shutter = "The shutter of the file cannot be used";
  lines("bottom-right", [levels, shutter, "Not for diagnostic use"]);
}

// Tools

function choose(name) {
  tool = name;
  for (const b of $("dock").querySelectorAll("[data-tool]")) b.setAttribute("aria-pressed", String(b.dataset.tool === name));
}

function zoom(factor) {
  view.zoom = Math.max(0.2, Math.min(40, view.zoom * factor));
  draw();
}

let drag = null;
$("stage").addEventListener("pointerdown", (e) => {
  if (!view || e.target.closest("#dock")) return;
  const by = e.button === 2 ? "zoom" : e.button === 1 ? "move" : tool;
  drag = { by, x: e.clientX, y: e.clientY, index };
  $("stage").setPointerCapture(e.pointerId);
});
$("stage").addEventListener("pointermove", (e) => {
  if (!drag || !view) return;
  const [dx, dy] = [e.clientX - drag.x, e.clientY - drag.y];
  if (drag.by === "scroll") {
    const room = Math.max(4, $("stage").clientHeight / series.frames / 1.5);
    go(drag.index + Math.round(dy / room));
    return;
  }
  [drag.x, drag.y] = [e.clientX, e.clientY];
  const image = kept.get(key(index));
  if (drag.by === "window" && image && !image.colour) {
    const step = Math.max(image.span, 1e-6) / 300;
    view.span = Math.max(image.method === 0 ? 1 : 1e-6, view.span + dx * step);
    view.center += dy * step;
    view.moved = true;
  } else if (drag.by === "zoom") {
    zoom(Math.exp(-dy / 200));
  } else if (drag.by === "move") {
    view.x += dx;
    view.y += dy;
  }
  draw();
});
for (const end of ["pointerup", "pointercancel"]) $("stage").addEventListener(end, () => { drag = null; });
$("stage").addEventListener("contextmenu", (e) => e.preventDefault());
$("stage").addEventListener("wheel", (e) => {
  e.preventDefault();
  if (!view) return;
  if (e.ctrlKey) zoom(Math.exp(-e.deltaY / 300));
  else if (e.deltaY) { stop(); go(index + Math.sign(e.deltaY)); }
}, { passive: false });
$("dock").addEventListener("click", (e) => {
  const button = e.target.closest("[data-tool]");
  if (button) choose(button.dataset.tool);
});

function reset() {
  view = null;
  draw();
}
$("reset").addEventListener("click", reset);

function stop() {
  cancelAnimationFrame(playing);
  playing = 0;
  $("play").textContent = "Play";
}

function play() {
  if (playing) return stop();
  if (!series || series.frames < 2) return;
  $("play").textContent = "Stop";
  let last = performance.now();
  const next = (now) => {
    const wait = 1000 / Number($("speed").value);
    // It waits for an image rather than leaving it out.
    if (now - last >= wait && !waiting.has(key(index))) {
      last = now - (now - last) % wait;
      go((index + 1) % series.frames);
    }
    playing = requestAnimationFrame(next);
  };
  playing = requestAnimationFrame(next);
}
$("play").addEventListener("click", play);

const showSpeed = () => { $("speed-text").textContent = `${$("speed").value}/s`; };
$("speed").addEventListener("input", showSpeed);

$("back").addEventListener("click", back);
function back() {
  closeStudy();
  show("list");
}

$("download").addEventListener("click", async () => {
  try {
    const { ticket } = await read(`/api/studies/${study.id}/ticket`, { body: {} });
    const link = element("a");
    link.href = `/api/download/${ticket}`;
    link.download = "study.zip";
    link.click();
  } catch (e) {
    $("stage-note").textContent = e.message;
  }
});

document.addEventListener("keydown", (e) => {
  if ($("viewer").hidden || !series || e.ctrlKey || e.altKey || e.metaKey) return;
  if (e.target.closest("input, select")) return;
  const steps = { ArrowUp: -1, ArrowLeft: -1, ArrowDown: 1, ArrowRight: 1, PageUp: -10, PageDown: 10, Home: -1e9, End: 1e9 };
  const tools = { w: "window", z: "zoom", m: "move", s: "scroll" };
  if (e.key in steps) { stop(); go(index + steps[e.key]); }
  else if (e.key.toLowerCase() in tools) choose(tools[e.key.toLowerCase()]);
  else if (e.key === " " && !e.target.closest("button")) play();
  else if (e.key.toLowerCase() === "r") reset();
  else if (e.key === "Escape") back();
  else return;
  e.preventDefault();
});

new ResizeObserver(draw).observe($("stage"));

// Start

choose("window");
showSpeed();
(async () => {
  if (!proof) return loggedOut();
  try {
    account = await read("/api/session");
    begun();
    await openList();
  } catch (e) {
    if ($("login").hidden) loggedOut(e.message);
  }
})();
