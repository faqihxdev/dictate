import { onRatio, placeGlass } from "./glass.js";

const { invoke } = window.__TAURI__.core;

/** @param {string} id */
const $ = (id) => /** @type {HTMLElement} */ (document.getElementById(id));
const panel = $("panel");
const scroller = $("scroll");
const content = $("content");
const keyEditor = $("keyEditor");
const keyInput = /** @type {HTMLInputElement} */ ($("key"));
const saveKey = /** @type {HTMLButtonElement} */ ($("saveKey"));
const replaceKey = /** @type {HTMLButtonElement} */ ($("replaceKey"));
const keyState = $("keyState");
const keyStatus = $("keyStatus");
const getKey = /** @type {HTMLButtonElement} */ ($("getKey"));
const mic = /** @type {HTMLSelectElement} */ ($("mic"));
const micName = $("micName");
const micStatus = $("micStatus");
const micError = $("micError");
const micFix = /** @type {HTMLButtonElement} */ ($("micFix"));
const optionsStatus = $("optionsStatus");
const dictStatus = $("dictStatus");
const failedSection = $("failedSection");
const failedList = $("failedList");
const failedStatus = $("failedStatus");
const openFailedDir = /** @type {HTMLButtonElement} */ ($("openFailedDir"));
const toggles = /** @type {HTMLInputElement[]} */ ([...document.querySelectorAll("[data-setting]")]);

/** @typedef {"sounds" | "single_line_terminals" | "smart_formatting" | "launch_at_login"} BoolSetting */
/** @typedef {keyof Settings} SettingKey */
/** @typedef {{ text: string, error?: boolean, verified?: boolean }} KeyMessage */
/** @typedef {{ text: string, error?: boolean, ok?: boolean }} FailedMessage */

// `confirmed` is what the app has saved; `wanted` is what the controls show.
// Saves run one at a time, each sending the latest `wanted`.
/** @type {Settings | null} */
let confirmed = null;
/** @type {Settings | null} */
let wanted = null;
/** @type {SettingsView | null} */
let view = null;
/** @type {KeyMessage | null} */
let keyMessage = null;
/** @type {FailedMessage | null} */
let failedMessage = null;
/** @type {Set<string>} */
const retryingIds = new Set();
let failedKey = "";
let checkingKey = false;
let replacingKey = false;
let micIds = "";
let loaded = false;
let inflight = 0;

const SVG = "http://www.w3.org/2000/svg";
/** @param {string} name */
function icon(name) {
  const svg = document.createElementNS(SVG, "svg");
  svg.setAttribute("class", "icon");
  svg.setAttribute("aria-hidden", "true");
  const use = document.createElementNS(SVG, "use");
  use.setAttribute("href", `#i-${name}`);
  svg.append(use);
  return svg;
}

/** The same "!" disc and check the overlay uses. @param {OverlayTone} kind */
function mark(kind) {
  const span = document.createElement("span");
  span.className = `mark ${kind}`;
  span.setAttribute("aria-hidden", "true");
  span.append(kind === "error" ? "!" : icon("check"));
  return span;
}

/**
 * A line of text that gives way when space runs out, and a note after it that doesn't.
 * @param {string} text
 * @param {string} note
 */
function noted(text, note) {
  const line = document.createElement("span");
  line.className = "line";
  line.textContent = text;
  const small = document.createElement("small");
  small.textContent = note;
  return [line, small];
}

/**
 * @param {HTMLElement} el
 * @param {string} text
 */
function setStatus(el, text, error = false, ok = false) {
  /** @type {OverlayTone | null} */
  const kind = error ? "error" : ok ? "ok" : null;
  el.replaceChildren(...(kind && text ? [mark(kind)] : []), text);
  el.classList.toggle("error", error);
  el.classList.toggle("ok", ok && !error);
  el.hidden = !text;
}

// A saved key is one quiet row. The field opens when there is something to do with it.
function renderKey() {
  if (!view) return;
  const problem = view.problem?.area === "key" ? { text: view.problem.text, error: true } : null;
  /** @type {KeyMessage | null} */
  const message = keyMessage ?? problem;
  const error = message?.error ?? false;
  const open = !view.has_key || replacingKey || checkingKey || error;
  keyState.textContent = checkingKey
    ? "Checking it with Gemini…"
    : !view.has_key
      ? "Needed to transcribe"
      : problem
        ? "Needs replacing"
        : "Saved";
  keyState.title = view.has_key ? (view.mac ? "Saved on this Mac" : "Saved in Windows Credential Manager") : "";
  setStatus(keyStatus, message?.text ?? "", error, Boolean(message?.verified));
  keyEditor.hidden = !open;
  keyInput.setAttribute("aria-invalid", String(error));
  keyInput.placeholder = view.has_key ? "Paste a new key" : "Paste your key";
  saveKey.classList.toggle("primary", Boolean(keyInput.value.trim()));
  saveKey.disabled = checkingKey || !keyInput.value.trim();
  saveKey.textContent = checkingKey ? "Checking…" : "Save";
  // A rejected key can't be kept, so there is nothing to cancel back to.
  replaceKey.hidden = !view.has_key || checkingKey || Boolean(problem);
  replaceKey.textContent = open ? "Cancel" : "Replace";
  getKey.hidden = view.has_key && !error;
  // Only a first run needs telling where the app lives.
  $("sub").hidden = view.has_key;
}

/** Drops an unsaved key and closes the field. */
function cancelKey() {
  keyInput.value = "";
  keyMessage = null;
  replacingKey = false;
  renderKey();
}

function renderDictionary() {
  if (!view) return;
  const n = view.dictionary_terms;
  // An empty dictionary still says when sync is working on it.
  $("dictInfo").textContent =
    n === 0 && !view.sync.active
      ? "Select a word anywhere and press Ctrl\u00a0+\u00a0Caps\u00a0Lock to add it"
      : `${n === 0 ? "Empty" : n === 1 ? "1 entry" : `${n} entries`} · ${view.sync.label}`;
}

/** @param {number} ms */
function formatDuration(ms) {
  const total = Math.max(1, Math.round(ms / 1000));
  return `${Math.floor(total / 60)}:${String(total % 60).padStart(2, "0")}`;
}

/** @param {number} ts */
function formatTime(ts) {
  const d = new Date(ts);
  const now = new Date();
  const time = d.toLocaleTimeString([], { hour: "numeric", minute: "2-digit" });
  if (d.toDateString() === now.toDateString()) return time;
  const yesterday = new Date(now);
  yesterday.setDate(now.getDate() - 1);
  if (d.toDateString() === yesterday.toDateString()) return `Yesterday, ${time}`;
  return `${d.toLocaleDateString([], { month: "short", day: "numeric" })}, ${time}`;
}

function renderFailed(force = false) {
  if (!view) return;
  const items = view.failed_recordings;
  const sig = `${items.map((r) => `${r.id}:${r.duration_ms}`).join("|")}|${[...retryingIds].sort().join(",")}`;
  failedSection.hidden = items.length === 0 && !failedMessage;
  openFailedDir.hidden = items.length === 0;
  failedStatus.setAttribute("role", failedMessage?.error ? "alert" : "status");
  setStatus(failedStatus, failedMessage?.text ?? "", Boolean(failedMessage?.error), Boolean(failedMessage?.ok));
  if (!force && sig === failedKey) return;
  failedKey = sig;
  failedList.hidden = items.length === 0;
  failedList.replaceChildren(
    ...items.map((rec, i) => {
      const li = document.createElement("li");
      li.className = "row";
      const when = formatTime(rec.ts_ms);
      const dur = formatDuration(rec.duration_ms);
      const meta = document.createElement("span");
      meta.className = "text";
      meta.append(...noted(when, dur));

      const busy = retryingIds.has(rec.id);
      const retryBtn = document.createElement("button");
      retryBtn.className = i === 0 ? "btn primary" : "btn";
      retryBtn.textContent = busy ? "Retrying…" : "Retry";
      retryBtn.disabled = busy;
      retryBtn.setAttribute("aria-label", `Retry ${dur} recording from ${when}`);
      retryBtn.addEventListener("click", () => retryFailed(rec.id));

      const discardBtn = document.createElement("button");
      discardBtn.className = "round";
      discardBtn.append(icon("x"));
      discardBtn.title = "Discard";
      discardBtn.disabled = busy;
      discardBtn.setAttribute("aria-label", `Discard ${dur} recording from ${when}`);
      discardBtn.addEventListener("click", () => discardFailed(rec.id));

      li.append(meta, retryBtn, discardBtn);
      return li;
    }),
  );
}

/** @param {string} id */
async function retryFailed(id) {
  if (retryingIds.has(id)) return;
  retryingIds.add(id);
  failedMessage = null;
  renderFailed(true);
  try {
    const res = await invoke("retry_failed_recording", { id });
    failedMessage = { text: res.message, ok: true };
  } catch (e) {
    failedMessage = { text: String(e), error: true };
  } finally {
    retryingIds.delete(id);
  }
  view = await invoke("get_settings");
  renderKey();
  renderFailed(true);
}

/** @param {string} id */
async function discardFailed(id) {
  if (retryingIds.has(id)) return;
  failedMessage = null;
  try {
    await invoke("discard_failed_recording", { id });
    view = await invoke("get_settings");
    renderFailed(true);
  } catch (e) {
    failedMessage = { text: String(e), error: true };
    renderFailed(true);
  }
}

function renderToggles() {
  if (!wanted) return;
  for (const t of toggles) {
    const field = /** @type {BoolSetting} */ (t.dataset.setting);
    t.checked = Boolean(wanted[field]);
  }
}

async function refresh() {
  view = await invoke("get_settings");
  // While a save is in flight the controls already show the newer choice.
  if (inflight === 0) {
    confirmed = view.settings;
    wanted = { ...confirmed };
    renderToggles();
  }
  const mac = view.mac;
  $("n-login").textContent = mac ? "Open at login" : "Start with Windows";
  $("d-login").textContent = mac ? "Opens in the menu bar when you log in" : "Opens in the tray when you sign in";
  for (const t of toggles) {
    const row = /** @type {HTMLElement} */ (t.closest(".row"));
    row.title = $(/** @type {string} */ (t.getAttribute("aria-describedby"))).textContent ?? "";
  }
  $("sub").textContent = mac
    ? "Runs in the menu bar. Click its icon to reopen."
    : "Runs in the tray. Reopen this window from Start.";
  renderKey();
  renderFailed();
  renderDictionary();
  renderStartupProblem();
  // A slow audio driver mustn't hold the window back: its row fills in when it answers.
  if (!loaded) setTimeout(openWindow, 400);
  await refreshMics(true);
}

function renderStartupProblem() {
  if (view?.problem?.area === "startup") setStatus(optionsStatus, view.problem.text, true);
}

// "Microphone (UGREEN Camera)" reads better as "UGREEN Camera".
/** @param {string | null | undefined} name */
const micLabel = (name) => {
  if (!name) return "";
  const m = name.match(/^[^()]+ \((.+)\)(.*)$/);
  return m ? `${m[1]}${m[2]}`.trim() : name;
};
// Very long names keep their start and their end, which is usually what
// differs, and cut between words.
/** @param {string | null | undefined} label */
const fit = (label, max = 31) => {
  if (!label || label.length <= max) return label ?? "";
  const words = label.split(" ");
  let head = "";
  let tail = "";
  for (const w of words) {
    if ((head + w).length > max - 14) break;
    head += `${w} `;
  }
  for (const w of [...words].reverse()) {
    if ((w + tail).length > 13) break;
    tail = ` ${w}${tail}`;
  }
  return head && tail ? `${head.trimEnd()} …${tail}` : `${label.slice(0, max - 13).trimEnd()}…${label.slice(-12)}`;
};

function renderMicFix() {
  if (!view) return;
  /** @type {ProblemFix | null} */
  const page = view.problem?.area === "mic" ? view.problem.fix : !mic.disabled ? null : "sound";
  micFix.hidden = !page;
  if (!page) return;
  micFix.dataset.page = page;
  micFix.textContent =
    page === "privacy"
      ? view.mac
        ? "Open microphone privacy settings"
        : "Open Windows microphone privacy settings"
      : view.mac
        ? "Open Sound settings"
        : "Open Windows Sound settings";
}

async function refreshMics(force = false) {
  if (!view || !wanted) return;
  const { default: fallback, devices } = await invoke("list_microphones");
  const ids = `${fallback}|${devices.map((d) => d.id).join("|")}`;
  if (!force && ids === micIds) return;
  micIds = ids;
  const chosen = wanted.microphone ?? "";
  const problem = view.problem?.area === "mic" ? view.problem.text : "";
  if (!devices.length) {
    mic.replaceChildren(new Option("No microphone found"));
    mic.disabled = true;
    mic.title = "";
    micName.replaceChildren(...noted("No microphone found", ""));
    setStatus(
      micStatus,
      problem ||
        (view.mac
          ? "Connect a microphone, or check Sound in System Settings."
          : "Plug in a microphone, or check Sound settings in Windows."),
      Boolean(problem),
    );
    renderMicFix();
    return;
  }
  mic.disabled = false;
  /** @type {Array<[string, string, string | null]>} */
  const options = [["", fallback ? `System default (${fit(micLabel(fallback), 20)})` : "System default", fallback]];
  const short = devices.map((d) => fit(micLabel(d.name)));
  // Two devices must never look alike: where shortening makes them equal, show the
  // original name, and number them if even those match.
  /** @type {Map<string, number>} */
  const seen = new Map();
  devices.forEach((d, i) => {
    const clash = short.filter((s) => s === short[i]).length > 1;
    let label = clash ? d.name : short[i];
    const count = (seen.get(label) ?? 0) + 1;
    seen.set(label, count);
    if (count > 1) label = `${label} (${count})`;
    options.push([d.id, label, d.name]);
  });
  const missing = Boolean(chosen) && !devices.some((d) => d.id === chosen);
  if (missing) {
    options.push([chosen, `${fit(micLabel(wanted.microphone_name), 20) || "Chosen mic"} (unplugged)`, wanted.microphone_name]);
  }
  mic.replaceChildren(
    ...options.map(([value, label, full]) => {
      const o = new Option(label, value, false, value === chosen);
      o.title = full ?? label;
      o.dataset.full = full ?? "";
      return o;
    }),
  );
  const selected = mic.selectedOptions[0];
  mic.title = selected?.dataset.full || selected?.label || "";
  micName.replaceChildren(
    ...(!chosen && fallback
      ? noted(fit(micLabel(fallback)), "default")
      : missing
        ? noted(fit(micLabel(wanted.microphone_name)) || "Chosen mic", "unplugged")
        : noted(selected?.label ?? "System default", "")),
  );
  setStatus(
    micStatus,
    problem || (missing ? `Using ${micLabel(fallback) || "the system default"} until it's plugged back in.` : ""),
    Boolean(problem),
  );
  renderMicFix();
}

/** @type {Promise<boolean>} */
let saving = Promise.resolve(true);
// Each field's edit count, so a failed save only undoes edits nothing has replaced.
/** @type {Partial<Record<SettingKey, number>>} */
const revision = {};
// Fields whose last save failed; their error stays until they save.
/** @type {Set<SettingKey>} */
const failed = new Set();

// Queues a save of the current `wanted`. If it fails, each field this change
// touched goes back to its saved value unless the user has changed it since.
/**
 * @param {SettingKey[]} fields
 * @param {(message: string) => void} onError
 */
function save(fields, onError) {
  const sent = /** @type {Partial<Record<SettingKey, number>>} */ (
    Object.fromEntries(fields.map((f) => [f, revision[f]]))
  );
  inflight++;
  saving = saving.then(async () => {
    if (!wanted || !confirmed) return false;
    const next = { ...wanted };
    try {
      await invoke("save_settings", { settings: next });
      confirmed = next;
      for (const f of fields) failed.delete(f);
      return true;
    } catch (e) {
      for (const f of fields) {
        if (revision[f] === sent[f]) restoreField(wanted, confirmed, f);
        failed.add(f);
      }
      renderToggles();
      onError(String(e));
      return false;
    } finally {
      inflight--;
    }
  });
  return saving;
}

/**
 * @template {SettingKey} K
 * @param {Settings} target
 * @param {Settings} source
 * @param {K} field
 */
function restoreField(target, source, field) {
  target[field] = source[field];
}

/**
 * @template {SettingKey} K
 * @param {K} field
 * @param {Settings[K]} value
 */
function edit(field, value) {
  if (!wanted) return;
  wanted[field] = value;
  revision[field] = (revision[field] ?? 0) + 1;
}

for (const t of toggles) {
  t.addEventListener("change", () => {
    const field = /** @type {BoolSetting} */ (t.dataset.setting);
    edit(field, t.checked);
    save([field], (message) => setStatus(optionsStatus, message, true)).then((ok) => {
      const stillFailing = toggles.some((x) => failed.has(/** @type {BoolSetting} */ (x.dataset.setting)));
      if (ok && !stillFailing) setStatus(optionsStatus, "");
    });
  });
}

mic.addEventListener("change", () => {
  const option = mic.selectedOptions[0];
  edit("microphone", mic.value || null);
  edit("microphone_name", mic.value ? option?.dataset.full || option?.label || null : null);
  save(["microphone", "microphone_name"], () => {}).then(async (ok) => {
    if (ok && view?.problem?.area === "mic") view.problem = null;
    await refreshMics(true);
    setStatus(micError, ok ? "" : "Couldn't switch microphones. Try again", !ok);
  });
});

micFix.addEventListener("click", () => {
  const page = /** @type {ProblemFix | undefined} */ (micFix.dataset.page);
  if (!page) return;
  invoke("open_system_settings", { page }).catch(() =>
    setStatus(micError, "Couldn't open system settings. Try again", true),
  );
});

keyInput.addEventListener("input", () => {
  if (keyMessage?.error) {
    keyMessage = null;
    replacingKey = true;
  }
  renderKey();
});

async function submitKey() {
  const submitted = keyInput.value;
  if (!submitted.trim() || checkingKey) return;
  // Save disables itself while checking; keep focus in the key form, not the page.
  if (document.activeElement === saveKey) keyInput.focus();
  checkingKey = true;
  keyMessage = null;
  renderKey();
  try {
    const saved = await invoke("set_api_key", { key: submitted });
    view = await invoke("get_settings");
    keyMessage = { text: saved.message, verified: saved.verified };
    if (keyInput.value === submitted) keyInput.value = "";
  } catch (e) {
    // A rejection only describes the key that was checked, not one typed since.
    keyMessage = keyInput.value === submitted ? { text: String(e), error: true } : null;
  }
  checkingKey = false;
  // A newer key typed meanwhile stays open to be saved.
  replacingKey = Boolean(keyInput.value);
  const wasEditing = keyEditor.contains(document.activeElement);
  renderKey();
  // Closing the field must not drop focus to the page.
  if (keyEditor.hidden && wasEditing) replaceKey.focus();
}

saveKey.addEventListener("click", submitKey);
keyInput.addEventListener("keydown", (e) => {
  if (e.key === "Enter") submitKey();
});
replaceKey.addEventListener("click", () => {
  if (!keyEditor.hidden) return cancelKey();
  keyMessage = null;
  replacingKey = true;
  renderKey();
  keyInput.focus();
});
getKey.addEventListener("click", () =>
  invoke("open_key_page").catch(() => {
    keyMessage = { text: "Couldn't open the browser. Go to aistudio.google.com/apikey", error: true };
    renderKey();
  }),
);
$("openDict").addEventListener("click", () =>
  invoke("open_dictionary")
    .then(() => setStatus(dictStatus, ""))
    .catch(() => setStatus(dictStatus, "Couldn't open the dictionary in a text editor. Try again", true)),
);
openFailedDir.addEventListener("click", () =>
  invoke("open_failed_recordings_dir").catch(() => {
    failedMessage = { text: "Couldn't open the recordings folder. Try again", error: true };
    renderFailed(true);
  }),
);
$("close").addEventListener("click", () => invoke("close_settings"));

/**
 * Whether `el` matches a selector that an older system's browser may not know.
 * @param {HTMLElement} el
 * @param {string} selector
 */
const is = (el, selector) => CSS.supports(`selector(${selector})`) && el.matches(selector);

document.addEventListener("keydown", (e) => {
  if (e.key !== "Escape" || e.defaultPrevented) return;
  // The browser closes an open menu with this same key.
  if (is($("shortcuts"), ":popover-open") || is(mic, ":open")) return;
  // A key typed but not saved is cleared by the first Esc, not lost with the window.
  if (keyInput.value || replacingKey) {
    cancelKey();
    if (!replaceKey.hidden) replaceKey.focus();
    return;
  }
  invoke("close_settings");
});

// Sync, the word count and plugged-in microphones change while the window is open.
setInterval(async () => {
  if (document.hidden || !view) return;
  const next = await invoke("get_settings");
  const problemChanged = JSON.stringify(next.problem) !== JSON.stringify(view.problem);
  view = { ...view, ...next, settings: view.settings };
  renderFailed();
  renderDictionary();
  if (problemChanged) {
    // A new key problem replaces an old success line; other sections' problems leave it.
    if (next.problem?.area === "key") keyMessage = null;
    renderKey();
    renderStartupProblem();
  }
  await refreshMics(problemChanged);
}, 5000);

/** Shows the window for the first time. */
function openWindow() {
  if (loaded) return;
  loaded = true;
  if (!keyEditor.hidden) keyInput.focus();
  fitWindow();
}

// The window takes the panel's natural height; past what the screen allows, the
// content scrolls.
let fitted = "";
async function fitWindow() {
  if (!loaded) return;
  /** @param {HTMLElement} el */
  const tall = (el) => el.getBoundingClientRect().height;
  const { paddingTop, paddingBottom } = getComputedStyle(document.body);
  const height = Math.ceil(parseFloat(paddingTop) + parseFloat(paddingBottom) + tall(panel) - tall(scroller) + tall(content));
  const ratio = window.devicePixelRatio;
  const key = `${height}@${ratio}`;
  if (key === fitted) return;
  fitted = key;
  const fits = await invoke("fit_settings", { height, ratio });
  scroller.classList.toggle("long", !fits);
  if (panel.classList.contains("shown")) return;
  requestAnimationFrame(() => {
    // macOS focuses the first control as the window opens, which would ring Close.
    if (document.activeElement === $("close")) $("close").blur();
    panel.classList.add("shown");
    placeGlass(panel, { ms: 120, enter: true });
  });
}

function trackGlass() {
  if (panel.classList.contains("shown")) placeGlass(panel);
}

new ResizeObserver(trackGlass).observe(panel);
new ResizeObserver(fitWindow).observe(content);
onRatio(() => {
  trackGlass();
  fitWindow();
});

window.addEventListener("focus", refresh);
refresh().finally(openWindow);
