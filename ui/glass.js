const { invoke } = window.__TAURI__.core;

export const reduceMotion = matchMedia("(prefers-reduced-motion: reduce)");

const nextFrame = () => new Promise(requestAnimationFrame);

let calls = 0;
let entering = false;
let width = 0;
let height = 0;

/**
 * Puts this window's desktop blur behind `el`, easing over `ms` like the page's own
 * transitions. `enter` fades it in already in place, and a null `el` fades it out.
 *
 * Blur outside the tinted box shows as a pale flash, so it grows once the page's change is
 * on screen, and shrinks right away.
 * @param {HTMLElement | null} el
 * @param {{ box?: DOMRect, ms?: number, enter?: boolean }} [motion] `box`: where `el` ends up, if it is still on its way
 */
export async function placeGlass(el, { box = el?.getBoundingClientRect(), ms = 0, enter = false } = {}) {
  const call = ++calls;
  let pane = null;
  entering = Boolean(el) && (entering || enter);
  if (el && box) {
    const ratio = window.devicePixelRatio;
    // Edges land on the same device pixels the page's own box is painted on.
    const [x, y] = [Math.round(box.x * ratio), Math.round(box.y * ratio)];
    pane = {
      x,
      y,
      width: Math.round(box.right * ratio) - x,
      height: Math.round(box.bottom * ratio) - y,
      radius: parseFloat(getComputedStyle(el).borderTopLeftRadius) * ratio,
    };
    const grows = entering || pane.width > width || pane.height > height;
    ({ width, height } = pane);
    if (grows) {
      await nextFrame();
      await Promise.allSettled(el.getAnimations().map((a) => a.ready));
      await nextFrame();
      if (call !== calls) return;
    }
  }
  const first = entering;
  entering = false;
  await invoke("place_glass", { pane, ms: reduceMotion.matches ? 0 : ms, enter: first });
}

/**
 * Runs now, and again whenever the display scale or Windows text size changes.
 * @param {() => void} run
 */
export function onRatio(run) {
  run();
  matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`).addEventListener("change", () => onRatio(run), {
    once: true,
  });
}
