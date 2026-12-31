// Records demo.webp: the real pill in ui/ on the made-up desktop in demo.html, cut together by demo.json.
// Setup once: npm install --prefix docs/images --no-save playwright-core && npx --prefix docs/images playwright-core install chromium
//             plus Rust and the readme-demo tool in ~/.agents/tools
// Run: node docs/images/demo.mjs [scratch folder] [--render]   (--render reuses the last recording)
import { chromium } from "playwright-core";
import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync } from "node:fs";
import { homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const args = process.argv.slice(2);
const scratch = args.find((arg) => !arg.startsWith("--")) ?? join(tmpdir(), "dictate-demo");
const tool = join(homedir(), ".agents", "tools", "readme-demo");
const here = (name) => fileURLToPath(new URL(name, import.meta.url));
const SITE = "http://demo.test/";
// A typical wait from release to paste.
const FINISHING = 0.65;

async function record() {
  const { prepare } = await import(pathToFileURL(join(tool, "capture.mjs")));
  const browser = await chromium.launch({
    channel: "chromium",
    headless: true,
    args: ["--ignore-gpu-blocklist", "--enable-gpu", ...(process.platform === "win32" ? ["--use-angle=d3d11"] : [])],
  });
  try {
    const page = await browser.newPage({ viewport: { width: 1360, height: 700 }, deviceScaleFactor: 2 });
    page.on("pageerror", (error) => console.error(error));
    await page.route(SITE + "**", (route) => {
      const path = new URL(route.request().url()).pathname.slice(1);
      return route.fulfill({ path: here(path.startsWith("ui/") ? `../../${path}` : "demo.html") });
    });
    const { scene } = await prepare(page, { slow: 10 });
    await page.addInitScript(() => {
      // Chromium slows the timestamps it passes to frame callbacks along with CSS animations, and
      // slowclock.mjs slows them again. The pill's meter and timer read them.
      const request = window.requestAnimationFrame;
      window.requestAnimationFrame = (run) => request(() => run(performance.now()));
      if (window === top) return;
      window.__TAURI__ = {
        event: { listen: async (event, handler) => top.app.listen(event, handler) },
        core: { invoke: async (command, args) => top.app.invoke(command, args) },
      };
    });
    await page.goto(SITE);
    await page.waitForFunction(() => window.app?.ready && document.fonts.status === "loaded");

    const app = (name, ...rest) => page.evaluate(([name, rest]) => void window.app[name](...rest), [name, rest]);
    const say = (text, seconds) => page.evaluate(([text, seconds]) => window.app.say(text, seconds), [text, seconds]);
    const words = (text) => `${text.trim().split(/\s+/).length} words`;
    const shot = (name, run) => scene(join(scratch, name), run);

    await app("show", "notes");
    await app("keys", "caps");
    await shot("hold", async ({ wait }) => {
      await wait(0.6);
      await app("press", "caps", true);
      await app("pill", "listening");
      await wait(0.35);
      await say("By Friday, once the charts are done.", 2.8);
      await wait(0.2);
    });

    await shot("paste", async ({ wait }) => {
      await app("press", "caps", false);
      await app("pill", "finishing");
      await wait(FINISHING);
      // What fit.rs makes of that sentence between "I'll send the draft" and the full stop.
      const fitted = " by Friday, once the charts are done";
      await app("paste", "fitted", fitted);
      await app("pill", "done", words(fitted));
      await wait(0.7);
      await app("pill", "hidden");
      await wait(0.3);
      await app("quiet");
      await wait(1.3);
    });

    const request = "Add a retry when an upload fails, then run the tests.";
    await app("show", "terminal");
    await shot("hands-free", async ({ wait }) => {
      await wait(0.5);
      await app("press", "caps", true);
      await app("pill", "listening");
      await wait(0.12);
      await app("press", "caps", false);
      await wait(0.13);
      await app("press", "caps", true);
      await app("pill", "handsfree");
      await wait(0.12);
      await app("press", "caps", false);
      await wait(0.25);
      await say(request, 3.4);
      await wait(0.2);
    });

    await shot("stop", async ({ wait }) => {
      await app("press", "caps", true);
      await app("pill", "finishing");
      await wait(0.12);
      await app("press", "caps", false);
      await wait(FINISHING - 0.12);
      await app("paste", "typed", request);
      await app("pill", "done", words(request));
      await wait(0.7);
      await app("pill", "hidden");
      await wait(0.3);
      await app("quiet");
      await wait(0.7);
    });

    await app("show", "notes");
    await app("keys", "ctrl", "caps");
    await shot("dictionary", async ({ page, wait, click }) => {
      await click(page.locator("#name"), 0.7);
      await click(page.locator("#name"), 0);
      await page.evaluate(() => document.getElementById("name").classList.add("selected"));
      await wait(0.45);
      await app("press", "ctrl", true);
      await wait(0.14);
      await app("press", "caps", true);
      await wait(0.12);
      await app("pill", "info", "Added “Loomwick”", "ok");
      await wait(0.2);
      await app("press", "caps", false);
      await app("press", "ctrl", false);
      await wait(1.3);
      await app("pill", "hidden");
      await wait(0.5);
    });
  } finally {
    await browser.close();
  }
}

mkdirSync(scratch, { recursive: true });
if (!args.includes("--render")) await record();
copyFileSync(here("demo.json"), join(scratch, "demo.json"));
const run = (...rest) =>
  execFileSync("cargo", ["run", "-qr", "--manifest-path", join(tool, "Cargo.toml"), "--", ...rest], { cwd: scratch, stdio: "inherit" });
run("render", "demo.json", "-o", here("demo.webp"), "--frames", "composed");
run("check", here("demo.webp"), "--against", "composed", "--sheet", "sheet.png");
