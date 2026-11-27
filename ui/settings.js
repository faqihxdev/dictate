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
  const message = checkingKey ? { text: "Checking the key with Gemini…" } : (keyMessage ?? problem);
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
  $("dictSync").textContent = n === 0 ? "Select a word anywhere and press Ctrl + Caps Lock to add it" : view.sync;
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
  renderMicFix();
}

let saving = Promise.resolve();

// Queues a save of the current `wanted`. If it fails, only the fields this change
// touched go back to their saved values; later changes are kept.
function save(fields, onError) {
  saving = saving.then(async () => {
    const next = { ...wanted };
    try {
      await invoke("save_settings", { settings: next });
      confirmed = next;
      return true;
    } catch (e) {
      for (const f of fields) wanted[f] = confirmed[f];
      renderToggles();
      onError(String(e));
      return false;
    }
  });
  return saving;
}

for (const t of toggles) {
  t.addEventListener("change", () => {
    const field = t.dataset.setting;
    wanted[field] = t.checked;
    save([field], (message) => setStatus(optionsStatus, message, true)).then((ok) => ok && setStatus(optionsStatus, ""));
  });
}

mic.addEventListener("change", () => {
  const option = mic.selectedOptions[0];
  wanted.microphone = mic.value || null;
  wanted.microphone_name = mic.value ? option.dataset.full || option.label : null;
  save(["microphone", "microphone_name"], () => {}).then(async (ok) => {
    if (ok && view.problem?.area === "mic") view.problem = null;
    await refreshMics(true);
    if (!ok) setStatus(micStatus, "Couldn't switch microphones. Try again", true);
  });
});

micFix.addEventListener("click", () =>
  invoke("open_system_settings", { page: micFix.dataset.page }).catch(() =>
    setStatus(micStatus, "Couldn't open system settings", true),
  ),
);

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
  keyInput.focus();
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
  if (e.key === "Escape" && !e.defaultPrevented) invoke("close_settings");
});

// Sync, the word count and plugged-in microphones change while the window is open.
setInterval(async () => {
  if (document.hidden) return;
  const next = await invoke("get_settings");
  const problemChanged = JSON.stringify(next.problem) !== JSON.stringify(view.problem);
  view = { ...view, ...next, settings: view.settings };
  renderDictionary();
  if (problemChanged) {
    keyMessage = null;
    renderKey();
  }
  await refreshMics(problemChanged);
}, 5000);

// The window takes its content's height, so nothing scrolls at any text size.
// It first sizes once everything has loaded, so it opens at its final height.
let fitted = 0;
let loaded = false;
function fitWindow() {
  if (!loaded) return;
  const height = Math.ceil(document.body.getBoundingClientRect().height);
  if (Math.abs(height - fitted) > 1) {
    fitted = height;
    invoke("fit_settings", { height, viewport: window.innerHeight });
  }
}
new ResizeObserver(fitWindow).observe(document.body);

window.addEventListener("focus", refresh);
refresh().finally(() => {
  loaded = true;
  fitWindow();
});
