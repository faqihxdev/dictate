const { invoke } = window.__TAURI__.core;

const $ = (id) => document.getElementById(id);
const keyInput = $("key");
const saveKey = $("saveKey");
const keyStatus = $("keyStatus");
const getKey = $("getKey");
const mic = $("mic");
const micStatus = $("micStatus");
const optionsStatus = $("optionsStatus");
const dictStatus = $("dictStatus");
const toggles = [...document.querySelectorAll("[data-setting]")];

// `confirmed` is what the app has saved; `wanted` is what the controls show.
// Saves run one at a time, each sending the latest `wanted`.
let confirmed = {};
let wanted = {};
let view = {};
let keyMessage = null;
let checkingKey = false;
let micIds = "";
let first = true;
let inflight = 0;

// The same "!" disc and check the overlay uses, as inline elements (the page's
// content security policy rules out data: images).
const SVG = "http://www.w3.org/2000/svg";
function mark(kind) {
  const span = document.createElement("span");
  span.className = `mark ${kind}`;
  span.setAttribute("aria-hidden", "true");
  if (kind === "error") {
    span.textContent = "!";
  } else {
    const svg = document.createElementNS(SVG, "svg");
    svg.setAttribute("viewBox", "0 0 10 10");
    const path = document.createElementNS(SVG, "path");
    path.setAttribute("d", "M1.5 5.2l2.3 2.3L8.5 2.8");
    svg.append(path);
    span.append(svg);
  }
  return span;
}

function setStatus(el, text, error = false, ok = false) {
  const kind = error ? "error" : ok ? "ok" : null;
  el.replaceChildren(...(kind && text ? [mark(kind)] : []), text);
  el.classList.toggle("error", error);
  el.classList.toggle("ok", ok && !error);
  el.hidden = !text;
}

function renderKey() {
  const store = view.mac ? "Saved on this Mac" : "Saved in Windows Credential Manager";
  const problem = view.problem?.area === "key" ? { text: view.problem.text, error: true } : null;
  const message = checkingKey ? { text: "Checking the key with Gemini…" } : (keyMessage ?? problem);
  const error = message?.error ?? false;
  setStatus(keyStatus, message?.text ?? (view.has_key ? store : "Dictate needs a Gemini API key to transcribe."), error, Boolean(keyMessage?.verified));
  keyInput.setAttribute("aria-invalid", String(error));
  keyInput.placeholder = view.has_key ? "Paste a new key to replace it" : "Paste key";
  saveKey.classList.toggle("primary", !view.has_key || error);
  saveKey.disabled = checkingKey || !keyInput.value.trim();
  saveKey.textContent = checkingKey ? "Checking…" : "Save";
  getKey.hidden = view.has_key && !error;
}

function renderDictionary() {
  const n = view.dictionary_terms;
  $("dictCount").textContent = n === 0 ? "No entries yet" : n === 1 ? "1 entry" : `${n} entries`;
  // An empty dictionary still says when sync is working on it.
  const syncing = view.sync && view.sync !== "Only on this device";
  $("dictSync").textContent = n === 0 && !syncing ? "Select a word anywhere and press Ctrl + Caps Lock to add it" : view.sync;
}

function renderToggles() {
  for (const t of toggles) t.checked = Boolean(wanted[t.dataset.setting]);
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
  $("sub").textContent = mac
    ? "Runs in the menu bar. Click its icon to reopen this window."
    : "Runs in the tray. Reopen this window from Start.";
  renderKey();
  renderDictionary();
  renderStartupProblem();
  await refreshMics(true);
  if (first) {
    first = false;
    if (!view.has_key || view.problem?.area === "key") keyInput.focus();
  }
}

function renderStartupProblem() {
  if (view.problem?.area === "startup") setStatus(optionsStatus, view.problem.text, true);
}

// "Microphone (UGREEN Camera)" reads better as "UGREEN Camera".
const micLabel = (name) => {
  const m = name?.match(/^[^()]+ \((.+)\)(.*)$/);
  return m ? `${m[1]}${m[2]}`.trim() : name;
};
// Very long names keep their start and their end, which is usually what
// differs, and cut between words.
const fit = (label, max = 38) => {
  if (!label || label.length <= max) return label;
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

const micFix = $("micFix");

function renderMicFix() {
  const page = view.problem?.area === "mic" ? view.problem.fix : !mic.disabled ? null : "sound";
  micFix.hidden = !page;
  if (!page) return;
  micFix.dataset.page = page;
  micFix.textContent = page === "privacy"
    ? (view.mac ? "Open microphone privacy settings" : "Open Windows microphone privacy settings")
    : (view.mac ? "Open Sound settings" : "Open Windows Sound settings");
}

async function refreshMics(force = false) {
  const { default: fallback, devices } = await invoke("list_microphones");
  const ids = `${fallback}|${devices.map((d) => d.id).join("|")}`;
  if (!force && ids === micIds) return;
  micIds = ids;
  const chosen = wanted.microphone ?? "";
  const problem = view.problem?.area === "mic" ? view.problem.text : "";
  if (!devices.length) {
    mic.replaceChildren(new Option("No microphone found"));
    mic.disabled = true;
    setStatus(micStatus, problem || (view.mac ? "Connect a microphone, or check Sound in System Settings." : "Plug in a microphone, or check Sound settings in Windows."), Boolean(problem));
    renderMicFix();
    return;
  }
  mic.disabled = false;
  const options = [["", fallback ? `System default (${fit(micLabel(fallback), 24)})` : "System default", fallback]];
  const short = devices.map((d) => fit(micLabel(d.name)));
  // Two devices must never look alike: where shortening makes them equal, show the
  // original name, and number them if even those match.
  const seen = new Map();
  devices.forEach((d, i) => {
    const clash = short.filter((s) => s === short[i]).length > 1;
    let label = clash ? d.name : short[i];
    const count = (seen.get(label) ?? 0) + 1;
    seen.set(label, count);
    if (count > 1) label = `${label} (${count})`;
    options.push([d.id, label, d.name]);
  });
  const missing = chosen && !devices.some((d) => d.id === chosen);
  if (missing) options.push([chosen, `${fit(micLabel(wanted.microphone_name), 26) ?? "Chosen mic"} (unplugged)`, wanted.microphone_name]);
  mic.replaceChildren(
    ...options.map(([value, label, full]) => {
      const o = new Option(label, value, false, value === chosen);
      o.title = full ?? label;
      o.dataset.full = full ?? "";
      return o;
    }),
  );
  describeMic(problem, missing ? fallback : null);
}

function describeMic(problem = "", fallback = null) {
  const selected = mic.selectedOptions[0];
  const full = selected?.dataset.full;
  mic.title = full || selected?.label || "";
  let text = "";
  if (fallback !== null) text = `Using ${micLabel(fallback) ?? "the system default"} until it's plugged back in.`;
  else if (full && micLabel(full) !== selected.label.replace(/^System default \((.*)\)$/, "$1")) text = micLabel(full);
  setStatus(micStatus, problem || text, Boolean(problem));
  renderMicFix();
}

let saving = Promise.resolve();
// Each field's edit count, so a failed save only undoes edits nothing has replaced.
const revision = {};
// Fields whose last save failed; their error stays until they save.
const failed = new Set();

// Queues a save of the current `wanted`. If it fails, each field this change
// touched goes back to its saved value unless the user has changed it since.
function save(fields, onError) {
  const sent = Object.fromEntries(fields.map((f) => [f, revision[f]]));
  inflight++;
  saving = saving.then(async () => {
    const next = { ...wanted };
    try {
      await invoke("save_settings", { settings: next });
      confirmed = next;
      for (const f of fields) failed.delete(f);
      return true;
    } catch (e) {
      for (const f of fields) {
        if (revision[f] === sent[f]) wanted[f] = confirmed[f];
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

function edit(field, value) {
  wanted[field] = value;
  revision[field] = (revision[field] ?? 0) + 1;
}

for (const t of toggles) {
  t.addEventListener("change", () => {
    const field = t.dataset.setting;
    edit(field, t.checked);
    save([field], (message) => setStatus(optionsStatus, message, true)).then((ok) => {
      const stillFailing = toggles.some((x) => failed.has(x.dataset.setting));
      if (ok && !stillFailing) setStatus(optionsStatus, "");
    });
  });
}

const micError = $("micError");

mic.addEventListener("change", () => {
  const option = mic.selectedOptions[0];
  edit("microphone", mic.value || null);
  edit("microphone_name", mic.value ? option.dataset.full || option.label : null);
  save(["microphone", "microphone_name"], () => {}).then(async (ok) => {
    if (ok && view.problem?.area === "mic") view.problem = null;
    await refreshMics(true);
    setStatus(micError, ok ? "" : "Couldn't switch microphones. Try again", !ok);
  });
});

micFix.addEventListener("click", () =>
  invoke("open_system_settings", { page: micFix.dataset.page }).catch(() =>
    setStatus(micError, "Couldn't open system settings. Try again", true),
  ),
);

keyInput.addEventListener("input", () => {
  if (keyMessage?.error) keyMessage = null;
  renderKey();
});

async function submitKey() {
  const submitted = keyInput.value;
  if (!submitted.trim() || checkingKey) return;
  // Save disables itself while checking; keep focus in the key form, not the page.
  if (document.activeElement === saveKey) keyInput.focus();
  checkingKey = true;
  renderKey();
  try {
    const saved = await invoke("set_api_key", { key: submitted });
    if (keyInput.value === submitted) keyInput.value = "";
    keyMessage = { text: saved.message, verified: saved.verified };
    view = await invoke("get_settings");
  } catch (e) {
    // A rejection only describes the key that was checked, not one typed since.
    keyMessage = keyInput.value === submitted ? { text: String(e), error: true } : null;
  }
  checkingKey = false;
  renderKey();
  // Only pull focus back if the user hasn't moved on.
  if (document.activeElement === document.body) keyInput.focus();
}

saveKey.addEventListener("click", submitKey);
keyInput.addEventListener("keydown", (e) => {
  if (e.key === "Enter") submitKey();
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
document.addEventListener("keydown", (e) => {
  if (e.key !== "Escape" || e.defaultPrevented) return;
  // A key typed but not saved is cleared by the first Esc, not lost with the window.
  if (document.activeElement === keyInput && keyInput.value) {
    keyInput.value = "";
    keyMessage = null;
    renderKey();
    return;
  }
  invoke("close_settings");
});

// Sync, the word count and plugged-in microphones change while the window is open.
setInterval(async () => {
  if (document.hidden) return;
  const next = await invoke("get_settings");
  const problemChanged = JSON.stringify(next.problem) !== JSON.stringify(view.problem);
  view = { ...view, ...next, settings: view.settings };
  renderDictionary();
  if (problemChanged) {
    // A new key problem replaces an old success line; other sections' problems leave it.
    if (next.problem?.area === "key") keyMessage = null;
    renderKey();
    renderStartupProblem();
  }
  await refreshMics(problemChanged);
}, 5000);

// The window takes its content's height. It first sizes once everything has
// loaded, so it opens at its final height. If that is taller than the screen
// allows (large Windows text), the page switches to a compact layout first.
let fitted = 0;
let loaded = false;
async function fitWindow() {
  if (!loaded) return;
  const height = Math.ceil(document.body.getBoundingClientRect().height);
  if (Math.abs(height - fitted) <= 1) return;
  fitted = height;
  const compact = document.body.classList.contains("compact");
  const fits = await invoke("fit_settings", { height, ratio: window.devicePixelRatio, compact });
  if (!fits && !compact) document.body.classList.add("compact");
}
new ResizeObserver(fitWindow).observe(document.body);

window.addEventListener("focus", refresh);
refresh().finally(() => {
  loaded = true;
  fitWindow();
});
