const { invoke } = window.__TAURI__.core;

const $ = (id) => document.getElementById(id);
const keyInput = $("key");
const saveKey = $("saveKey");
const keyStatus = $("keyStatus");
const getKey = $("getKey");
const mic = $("mic");
const micStatus = $("micStatus");
const optionsStatus = $("optionsStatus");
const toggles = [...document.querySelectorAll("[data-setting]")];

// What is saved. Controls only change it after a save succeeds.
let saved = {};
let view = {};
let keyMessage = null;

function setStatus(el, text, error = false) {
  el.textContent = text;
  el.classList.toggle("error", error);
  el.hidden = !text;
}

function renderKey() {
  const store = view.mac ? "Saved on this Mac" : "Saved in Windows Credential Manager";
  const error = keyMessage?.error ?? false;
  setStatus(keyStatus, keyMessage?.text ?? (view.has_key ? store : "Dictate needs a Gemini API key to transcribe."), error);
  keyStatus.hidden = false;
  keyInput.setAttribute("aria-invalid", String(error));
  keyInput.placeholder = view.has_key ? "Paste a new key to replace it" : "Paste key";
  saveKey.classList.toggle("primary", !view.has_key);
  saveKey.disabled = !keyInput.value.trim();
  getKey.hidden = view.has_key && !error;
}

function renderDictionary() {
  const n = view.dictionary_terms;
  $("dictCount").textContent = n === 1 ? "1 entry" : `${n} entries`;
  $("dictSync").textContent = view.sync;
}

async function refresh() {
  view = await invoke("get_settings");
  saved = view.settings;
  for (const t of toggles) t.checked = Boolean(saved[t.dataset.setting]);
  const mac = view.mac;
  $("n-login").textContent = mac ? "Open at login" : "Start with Windows";
  $("d-login").textContent = mac ? "Opens in the menu bar when you log in" : "Opens in the tray when you sign in";
  $("sub").textContent = mac
    ? "Keeps running in the menu bar. Click its icon to come back here."
    : "Keeps running in the tray. Click its icon to come back here.";
  renderKey();
  renderDictionary();
  await refreshMics();
}

// "Microphone (UGREEN Camera)" reads better as "UGREEN Camera".
const micLabel = (name) => name?.match(/^[^()]+ \((.+)\)$/)?.[1] ?? name;

async function refreshMics() {
  const { default: fallback, devices } = await invoke("list_microphones");
  const chosen = saved.microphone ?? "";
  if (!devices.length) {
    mic.replaceChildren(new Option("No microphone found"));
    mic.disabled = true;
    setStatus(micStatus, view.mac ? "Connect a microphone, or check Sound in System Settings." : "Plug in a microphone, or check Sound settings in Windows.");
    return;
  }
  mic.disabled = false;
  const options = [["", fallback ? `System default (${micLabel(fallback)})` : "System default"]];
  for (const d of devices) options.push([d.id, micLabel(d.name)]);
  const missing = chosen && !devices.some((d) => d.id === chosen);
  if (missing) options.push([chosen, `${micLabel(saved.microphone_name) ?? "Chosen mic"} (unplugged)`]);
  mic.replaceChildren(
    ...options.map(([value, label]) => {
      const o = new Option(label, value, false, value === chosen);
      o.title = label;
      return o;
    }),
  );
  mic.title = mic.selectedOptions[0]?.label ?? "";
  setStatus(micStatus, missing ? `Using ${micLabel(fallback) ?? "the system default"} until it's plugged back in.` : "");
}

async function save(next, onError) {
  try {
    await invoke("save_settings", { settings: next });
    saved = next;
    setStatus(optionsStatus, "");
    return true;
  } catch (e) {
    onError(String(e));
    return false;
  }
}

for (const t of toggles) {
  t.addEventListener("change", () => {
    const next = { ...saved, [t.dataset.setting]: t.checked };
    save(next, (message) => {
      t.checked = Boolean(saved[t.dataset.setting]);
      setStatus(optionsStatus, message, true);
    });
  });
}

mic.addEventListener("change", () => {
  const option = mic.selectedOptions[0];
  const next = { ...saved, microphone: mic.value || null, microphone_name: mic.value ? option.label : null };
  mic.title = option?.label ?? "";
  save(next, (message) => {
    mic.value = saved.microphone ?? "";
    setStatus(micStatus, message, true);
  }).then((ok) => ok && refreshMics());
});

keyInput.addEventListener("input", () => {
  if (keyMessage?.error) keyMessage = null;
  renderKey();
});

async function submitKey() {
  if (!keyInput.value.trim() || saveKey.disabled) return;
  saveKey.disabled = true;
  saveKey.textContent = "Checking…";
  try {
    const text = await invoke("set_api_key", { key: keyInput.value });
    keyInput.value = "";
    keyMessage = { text };
    view = await invoke("get_settings");
  } catch (e) {
    keyMessage = { text: String(e), error: true };
  }
  saveKey.textContent = "Save";
  renderKey();
  if (keyMessage?.error) keyInput.focus();
}

saveKey.addEventListener("click", submitKey);
keyInput.addEventListener("keydown", (e) => {
  if (e.key === "Enter") submitKey();
});
getKey.addEventListener("click", () => invoke("open_key_page"));
$("openDict").addEventListener("click", () => invoke("open_dictionary"));
document.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && !e.defaultPrevented) invoke("close_settings");
});

// Sync and the word count change in the background while the window is open.
setInterval(async () => {
  if (document.hidden) return;
  view = { ...view, ...(await invoke("get_settings")) };
  renderDictionary();
}, 10000);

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
