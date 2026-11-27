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

function setStatus(el, text, error = false) {
  el.textContent = text;
  el.classList.toggle("error", error);
  el.hidden = !text;
}

function renderKey() {
  const store = view.mac ? "Saved on this Mac" : "Saved in Windows Credential Manager";
  const problem = view.problem?.area === "key" ? { text: view.problem.text, error: true } : null;
  const message = keyMessage ?? problem;
  const error = message?.error ?? false;
  setStatus(keyStatus, message?.text ?? (view.has_key ? store : "Dictate needs a Gemini API key to transcribe."), error);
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
  $("dictSync").textContent = n === 0 ? "Select a word anywhere and press Ctrl + Caps Lock to add it" : view.sync;
}

function renderToggles() {
  for (const t of toggles) t.checked = Boolean(wanted[t.dataset.setting]);
}

async function refresh() {
  view = await invoke("get_settings");
  confirmed = view.settings;
  wanted = { ...confirmed };
  renderToggles();
  const mac = view.mac;
  $("n-login").textContent = mac ? "Open at login" : "Start with Windows";
  $("d-login").textContent = mac ? "Opens in the menu bar when you log in" : "Opens in the tray when you sign in";
  $("sub").textContent = mac
    ? "Runs in the menu bar. Click its icon to come back here."
    : "Runs in the tray. Reopen it from Start or the tray.";
  renderKey();
  renderDictionary();
  await refreshMics(true);
  if (first) {
    first = false;
    if (!view.has_key || view.problem?.area === "key") keyInput.focus();
  }
}

// "Microphone (UGREEN Camera)" reads better as "UGREEN Camera".
const micLabel = (name) => {
  const m = name?.match(/^[^()]+ \((.+)\)(.*)$/);
  return m ? `${m[1]}${m[2]}`.trim() : name;
};
// Very long names keep their start and their end, which is usually what differs.
const fit = (label, max = 38) =>
  label && label.length > max ? `${label.slice(0, max - 13).trimEnd()}…${label.slice(-12).trimStart()}` : label;

async function refreshMics(force = false) {
  const { default: fallback, devices } = await invoke("list_microphones");
  const ids = devices.map((d) => d.id).join("|");
  if (!force && ids === micIds) return;
  micIds = ids;
  const chosen = wanted.microphone ?? "";
  const problem = view.problem?.area === "mic" ? view.problem.text : "";
  if (!devices.length) {
    mic.replaceChildren(new Option("No microphone found"));
    mic.disabled = true;
    setStatus(micStatus, problem || (view.mac ? "Connect a microphone, or check Sound in System Settings." : "Plug in a microphone, or check Sound settings in Windows."), Boolean(problem));
    return;
  }
  mic.disabled = false;
  const options = [["", fallback ? `System default (${fit(micLabel(fallback), 24)})` : "System default", fallback]];
  for (const d of devices) options.push([d.id, fit(micLabel(d.name)), d.name]);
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
  else if (full && micLabel(full) !== selected.label.replace(/^System default \((.*)\)$/, "$1")) text = full;
  setStatus(micStatus, problem || text, Boolean(problem));
}

let saving = Promise.resolve();

// Queues a save of the current `wanted`. On failure the controls return to `confirmed`.
function save(onError) {
  saving = saving.then(async () => {
    const next = { ...wanted };
    try {
      await invoke("save_settings", { settings: next });
      confirmed = next;
      setStatus(optionsStatus, "");
    } catch (e) {
      wanted = { ...confirmed };
      renderToggles();
      onError(String(e));
    }
  });
  return saving;
}

for (const t of toggles) {
  t.addEventListener("change", () => {
    wanted[t.dataset.setting] = t.checked;
    save((message) => setStatus(optionsStatus, message, true));
  });
}

mic.addEventListener("change", () => {
  const option = mic.selectedOptions[0];
  wanted.microphone = mic.value || null;
  wanted.microphone_name = mic.value ? option.dataset.full || option.label : null;
  if (view.problem?.area === "mic") view.problem = null;
  save((message) => setStatus(micStatus, message, true)).then(() => refreshMics(true));
});

keyInput.addEventListener("input", () => {
  if (keyMessage?.error) keyMessage = null;
  renderKey();
});

async function submitKey() {
  const submitted = keyInput.value;
  if (!submitted.trim() || checkingKey) return;
  checkingKey = true;
  renderKey();
  try {
    const text = await invoke("set_api_key", { key: submitted });
    if (keyInput.value === submitted) keyInput.value = "";
    keyMessage = { text };
    view = await invoke("get_settings");
  } catch (e) {
    keyMessage = { text: String(e), error: true };
  }
  checkingKey = false;
  renderKey();
  if (keyMessage?.error) keyInput.focus();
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
    .catch((e) => setStatus(dictStatus, `Couldn't open the dictionary: ${e}`, true)),
);
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && !e.defaultPrevented) invoke("close_settings");
});

// Sync, the word count and plugged-in microphones change while the window is open.
setInterval(async () => {
  if (document.hidden) return;
  const next = await invoke("get_settings");
  view = { ...view, ...next, settings: view.settings };
  renderDictionary();
  await refreshMics();
}, 5000);

// The window takes its content's height, so nothing scrolls at any text size.
let fitted = 0;
new ResizeObserver(() => {
  const height = Math.ceil(document.body.getBoundingClientRect().height);
  if (Math.abs(height - fitted) > 1) {
    fitted = height;
    invoke("fit_settings", { height });
  }
}).observe(document.body);

window.addEventListener("focus", refresh);
refresh();
