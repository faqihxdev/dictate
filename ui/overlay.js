(() => {
  "use strict";

  const { listen } = window.__TAURI__.event;
  const { invoke } = window.__TAURI__.core;

  const BAR_COUNT = 18;
  const SHIFT_MS = 45;
  const SILENCE_HINT_MS = 1500;
  const pill = /** @type {HTMLElement} */ (document.getElementById("pill"));
  const barsEl = /** @type {HTMLElement} */ (document.getElementById("bars"));
  const timer = /** @type {HTMLElement} */ (document.getElementById("timer"));
  const msg = /** @type {HTMLElement} */ (document.getElementById("msg"));
  const live = /** @type {HTMLElement} */ (document.getElementById("live"));
  const reduceMotion = matchMedia("(prefers-reduced-motion: reduce)");

  /** @type {Partial<Record<OverlayState, string>>} */
  const SPOKEN = {
    listening: "Recording",
    handsfree: "Recording hands-free",
    finishing: "Transcribing",
  };

  /** @type {OverlayConfig | null} */
  let config = null;
  invoke("overlay_config").then((c) => {
    config = c;
  });

  const bars = Array.from({ length: BAR_COUNT }, () => barsEl.appendChild(document.createElement("i")));
  const history = Array.from({ length: BAR_COUNT }, () => 0);
  let level = 0;
  let smoothed = 0;
  let raf = 0;
  let lastShift = 0;
  let handsFreeStart = 0;
  let lastSecond = -1;

  // Speech RMS sits around 0.01 to 0.2; a square-root curve makes quiet speech visible.
  /** @param {number} v */
  const toHeight = (v) => Math.min(1, Math.max(0.12, Math.sqrt(v) * 2.6));

  /** @param {number} now */
  function frame(now) {
    raf = requestAnimationFrame(frame);
    checkSilence(now);
    smoothed += (level - smoothed) * 0.5;
    if (now - lastShift >= SHIFT_MS) {
      lastShift = now;
      history.shift();
      history.push(smoothed);
      for (let i = 0; i < BAR_COUNT; i++) {
        bars[i].style.transform = `scaleY(${toHeight(history[i]).toFixed(3)})`;
      }
    }
    if (pill.dataset.state === "handsfree" && config) {
      const s = Math.floor((now - handsFreeStart) / 1000);
      if (s !== lastSecond) {
        lastSecond = s;
        const left = config.hands_free_max_s - s;
        const ending = left <= config.warn_s;
        /** @param {number} n */
        const clock = (n) => `${Math.floor(n / 60)}:${String(n % 60).padStart(2, "0")}`;
        const text = ending ? `−${clock(Math.max(0, left))}` : clock(s);
        if (ending !== timer.classList.contains("ending")) {
          resize(() => {
            timer.classList.toggle("ending", ending);
            timer.textContent = text;
          });
          if (ending) live.textContent = `${config.warn_s} seconds left, then it pastes`;
        } else {
          timer.textContent = text;
        }
      }
    }
  }

  // Applies a change and eases the pill from its old width to its new one.
  /** @param {() => void} change */
  function resize(change, animate = true) {
    const from = layoutRect().width;
    change();
    pill.style.width = "";
    const final = layoutRect();
    reportPill(final);
    if (!animate || reduceMotion.matches || pill.hidden || Math.abs(final.width - from) < 1) return;
    pill.style.width = `${from}px`;
    pill.getBoundingClientRect();
    pill.style.width = `${final.width}px`;
  }

  // The pill's box without transforms. getBoundingClientRect includes the entrance
  // animation's scale, so measuring during it would lock the pill too narrow.
  function layoutRect() {
    return new DOMRect(pill.offsetLeft, pill.offsetTop, parseFloat(getComputedStyle(pill).width), pill.offsetHeight);
  }

  // Tells the app where the pill ends up, so only the pill itself catches clicks,
  // from the first frame of the transition.
  /** @param {DOMRect} r */
  function reportPill(r) {
    if (pill.dataset.state !== "handsfree") return;
    invoke("overlay_pill", { x: r.x, y: r.y, width: r.width, height: r.height });
  }

  let loudest = 0;
  let recordingSince = 0;

  // A muted or dead microphone shows while you talk, not only after you release.
  /** @param {number} now */
  function checkSilence(now) {
    const recording = pill.dataset.state === "listening" || pill.dataset.state === "handsfree";
    if (!recording || !config || pill.classList.contains("prompt")) return;
    loudest = Math.max(loudest, level);
    const silent = loudest < config.silent && now - recordingSince > SILENCE_HINT_MS;
    if (silent !== pill.classList.contains("silent")) {
      resize(() => {
        pill.classList.toggle("silent", silent);
        msg.replaceChildren(...renderText(silent ? (pill.dataset.state === "handsfree" ? "No signal" : "No mic signal") : ""));
        pill.dataset.tone = silent ? "error" : "";
      });
      if (silent) live.textContent = "No sound from the microphone";
    }
  }

  // "Added “Some long term”" keeps its closing quote when the term is cut short.
  /** @param {string | undefined} text */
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

  /** @param {boolean} on */
  function animate(on) {
    if (on && !raf) {
      raf = requestAnimationFrame(frame);
    } else if (!on && raf) {
      cancelAnimationFrame(raf);
      raf = 0;
    }
  }

  let fading = 0;

  // Hiding fades the pill out briefly; anything shown meanwhile cancels the fade.
  /** @param {OverlayView} view */
  function setState(view) {
    clearTimeout(fading);
    pill.classList.remove("out");
    if (view.state === "hidden" && !pill.hidden && !reduceMotion.matches) {
      pill.classList.add("out");
      fading = setTimeout(() => {
        pill.classList.remove("out");
        apply(view);
      }, 100);
      return;
    }
    apply(view);
  }

  /** @param {OverlayView} view */
  function apply({ state, text, tone }) {
    const previous = pill.dataset.state;
    const wasHidden = pill.hidden;
    resize(() => {
      pill.dataset.state = state;
      pill.dataset.tone = tone ?? "";
      pill.classList.remove("silent");
      // Text during hands-free is a prompt such as "Esc again to discard".
      pill.classList.toggle("prompt", state === "handsfree" && Boolean(text));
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
      loudest = 0;
      recordingSince = performance.now();
    }
    if (state === "handsfree" && previous !== "handsfree") {
      handsFreeStart = performance.now();
      lastSecond = -1;
    }
    animate(state === "listening" || state === "handsfree");
  }

  // Windows text scaling makes the page's pixels larger than the display scale
  // alone; the app grows the window to match, so the pill keeps its layout.
  function reportScale() {
    invoke("overlay_scale", { ratio: window.devicePixelRatio });
    matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`).addEventListener("change", reportScale, { once: true });
  }
  reportScale();

  listen("overlay", (e) => setState(e.payload));
  listen("level", (e) => {
    level = e.payload;
  });
  /** @type {HTMLButtonElement} */ (document.getElementById("stop")).addEventListener("click", () =>
    invoke("overlay_action", { action: "stop" }),
  );
  /** @type {HTMLButtonElement} */ (document.getElementById("cancel")).addEventListener("click", () =>
    invoke("overlay_action", { action: "cancel" }),
  );
})();
