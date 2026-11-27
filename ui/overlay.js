const { listen } = window.__TAURI__.event;
const { invoke } = window.__TAURI__.core;

const BAR_COUNT = 18;
const SHIFT_MS = 45;
// Matches HANDS_FREE_MAX in controller.rs.
const HANDS_FREE_MAX_S = 590;
const WARN_S = 20;
const pill = document.getElementById("pill");
const barsEl = document.getElementById("bars");
const timer = document.getElementById("timer");
const msg = document.getElementById("msg");
const live = document.getElementById("live");
const reduceMotion = matchMedia("(prefers-reduced-motion: reduce)");

const SPOKEN = {
  listening: "Recording",
  handsfree: "Recording hands-free",
  finishing: "Transcribing",
};

const bars = Array.from({ length: BAR_COUNT }, () => barsEl.appendChild(document.createElement("i")));
const history = new Array(BAR_COUNT).fill(0);
let level = 0;
let smoothed = 0;
let raf = 0;
let lastShift = 0;
let handsFreeStart = 0;
let lastSecond = -1;

// Speech RMS sits around 0.01 to 0.2; a square-root curve makes quiet speech visible.
const toHeight = (v) => Math.min(1, Math.max(0.12, Math.sqrt(v) * 2.6));

function frame(now) {
  raf = requestAnimationFrame(frame);
  smoothed += (level - smoothed) * 0.5;
  if (now - lastShift >= SHIFT_MS) {
    lastShift = now;
    history.shift();
    history.push(smoothed);
    for (let i = 0; i < BAR_COUNT; i++) {
      bars[i].style.transform = `scaleY(${toHeight(history[i]).toFixed(3)})`;
    }
  }
  if (pill.dataset.state === "handsfree") {
    const s = Math.floor((now - handsFreeStart) / 1000);
    if (s !== lastSecond) {
      lastSecond = s;
      const left = HANDS_FREE_MAX_S - s;
      const ending = left <= WARN_S;
      const text = ending ? `${Math.max(0, left)}s left` : `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
      if (ending !== timer.classList.contains("ending")) {
        resize(() => {
          timer.classList.toggle("ending", ending);
          timer.textContent = text;
        });
        if (ending) live.textContent = `${WARN_S} seconds left, then it pastes`;
      } else {
        timer.textContent = text;
      }
    }
  }
}

// Applies a change and eases the pill from its old width to its new one.
function resize(change, animate = true) {
  const from = pill.getBoundingClientRect().width;
  change();
  pill.style.width = "";
  if (!animate || reduceMotion.matches || pill.hidden) return reportPill();
  const to = pill.getBoundingClientRect().width;
  if (Math.abs(to - from) < 1) return reportPill();
  pill.style.width = `${from}px`;
  pill.getBoundingClientRect();
  pill.style.width = `${to}px`;
  setTimeout(reportPill, 160);
}

// Tells the app where the pill is, so only the pill itself catches clicks.
function reportPill() {
  if (pill.dataset.state !== "handsfree") return;
  const r = pill.getBoundingClientRect();
  invoke("overlay_pill", { x: r.x, y: r.y, width: r.width, height: r.height });
}

// "Added “Some long term”" keeps its closing quote when the term is cut short.
function renderText(text) {
  const quoted = text?.match(/^(.*“)(.+)(”.*)$/);
  if (!quoted) {
    const span = document.createElement("span");
    span.textContent = text ?? "";
    return text ? [span] : [];
  }
  return quoted.slice(1).map((part, i) => {
    const span = document.createElement("span");
    span.textContent = part;
    if (i !== 1) span.className = "fixed";
    return span;
  });
}

function animate(on) {
  if (on && !raf) {
    raf = requestAnimationFrame(frame);
  } else if (!on && raf) {
    cancelAnimationFrame(raf);
    raf = 0;
  }
}

function setState({ state, text, tone }) {
  const previous = pill.dataset.state;
  const wasHidden = pill.hidden;
  resize(() => {
    pill.dataset.state = state;
    pill.dataset.tone = tone ?? "";
    pill.hidden = state === "hidden";
    msg.replaceChildren(...renderText(text));
    msg.title = text || "";
    if (state === "handsfree" && previous !== "handsfree") {
      timer.classList.remove("ending");
      timer.textContent = "0:00";
    }
  }, !wasHidden);
  if (state !== "hidden") {
    const spoken = state === "done" ? `Pasted, ${text}` : tone === "error" ? `Error: ${text}` : text ?? SPOKEN[state];
    live.textContent = spoken ?? "";
  }
  if (state === "listening" && previous !== "handsfree") {
    history.fill(0);
    level = smoothed = 0;
  }
  if (state === "handsfree" && previous !== "handsfree") {
    handsFreeStart = performance.now();
    lastSecond = -1;
  }
  animate(state === "listening" || state === "handsfree");
}

listen("overlay", (e) => setState(e.payload));
listen("level", (e) => { level = e.payload; });
document.getElementById("stop").addEventListener("click", () => invoke("overlay_action", { action: "stop" }));
document.getElementById("cancel").addEventListener("click", () => invoke("overlay_action", { action: "cancel" }));
