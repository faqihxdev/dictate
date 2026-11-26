const { invoke } = window.__TAURI__.core;

const keyInput = document.getElementById("key");
const keyStatus = document.getElementById("keyStatus");
const toggles = [...document.querySelectorAll("[data-setting]")];
let settings = {};

async function refresh() {
  const view = await invoke("get_settings");
  settings = view.settings;
  for (const t of toggles) t.checked = Boolean(settings[t.dataset.setting]);
  const store = view.mac ? "Saved on this Mac" : "Saved in Windows Credential Manager";
  keyStatus.textContent = view.has_key ? store : "Get a key at aistudio.google.com/apikey";
  keyInput.placeholder = view.has_key ? "••••••••  (saved)" : "Paste key";
  document.getElementById("dictCount").textContent = `${view.dictionary_terms} words`;
  document.getElementById("dictSync").textContent = view.sync;
  document.getElementById("loginLabel").textContent = view.mac ? "Open at login" : "Start with Windows";
  await refreshMics();
}

const mic = document.getElementById("mic");

async function refreshMics() {
  const { default: fallback, devices } = await invoke("list_microphones");
  const options = [["", fallback ? `System default · ${fallback}` : "System default"]];
  for (const d of devices) options.push([d.id, d.name]);
  const chosen = settings.microphone ?? "";
  if (chosen && !devices.some((d) => d.id === chosen)) options.push([chosen, "Chosen mic · unplugged, using default"]);
  mic.replaceChildren(...options.map(([value, label]) => new Option(label, value, false, value === chosen)));
}

mic.addEventListener("change", async () => {
  const previous = settings.microphone;
  settings.microphone = mic.value || null;
  try {
    await invoke("save_settings", { settings });
  } catch (e) {
    settings.microphone = previous;
    mic.value = previous ?? "";
  }
});

document.getElementById("saveKey").addEventListener("click", async () => {
  try {
    await invoke("set_api_key", { key: keyInput.value });
    keyInput.value = "";
    await refresh();
  } catch (e) {
    keyStatus.textContent = String(e);
  }
});
keyInput.addEventListener("keydown", (e) => {
  if (e.key === "Enter") document.getElementById("saveKey").click();
});

for (const t of toggles) {
  t.addEventListener("change", async () => {
    settings[t.dataset.setting] = t.checked;
    try {
      await invoke("save_settings", { settings });
    } catch (e) {
      t.checked = !t.checked;
    }
  });
}

document.getElementById("openDict").addEventListener("click", () => invoke("open_dictionary"));
window.addEventListener("focus", refresh);
refresh();
