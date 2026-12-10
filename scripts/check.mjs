import { spawnSync } from "node:child_process";

const pnpmCmd = (args) => {
  if (process.env.npm_execpath?.endsWith(".cjs") || process.env.npm_execpath?.endsWith(".js")) {
    return [process.execPath, [process.env.npm_execpath, ...args]];
  }
  return process.platform === "win32" ? ["cmd.exe", ["/d", "/s", "/c", "pnpm", ...args]] : ["pnpm", args];
};

const checks = [
  pnpmCmd(["exec", "oxlint", "-D", "import/no-cycle", "--import-plugin", "--deny-warnings", "ui", "sync/src", "sync/test"]),
  pnpmCmd(["exec", "tsc", "--noEmit", "-p", "tsconfig.ui.json"]),
  pnpmCmd(["--dir", "sync", "check"]),
  ["cargo", ["clippy", "--manifest-path", "src-tauri/Cargo.toml", "--all-targets", "--", "-D", "warnings"]],
  ["cargo", ["test", "--manifest-path", "src-tauri/Cargo.toml"]],
];

for (const [cmd, args] of checks) {
  console.log(`\n> ${cmd} ${args.join(" ")}`);
  const res = spawnSync(cmd, args, { stdio: "inherit" });
  if (res.status !== 0) process.exit(res.status ?? 1);
}
