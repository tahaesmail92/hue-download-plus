// Builds the browser bridge (hue-nmhost) and puts it where Tauri expects
// its sidecar: src-tauri/binaries/hue-nmhost-<target triple>[.exe]
import { execSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const release = process.argv.includes("--release");
const triple =
  process.env.TAURI_ENV_TARGET_TRIPLE ||
  execSync("rustc -vV").toString().match(/host: (\S+)/)[1];
const root = path.resolve(import.meta.dirname, "../../..");
const ext = triple.includes("windows") ? ".exe" : "";

execSync(`cargo build -p hue-nmhost --target ${triple}${release ? " --release" : ""}`, {
  cwd: root,
  stdio: "inherit",
});
const built = path.join(root, "target", triple, release ? "release" : "debug", `hue-nmhost${ext}`);
const dest = path.join(import.meta.dirname, "../src-tauri/binaries", `hue-nmhost-${triple}${ext}`);
fs.mkdirSync(path.dirname(dest), { recursive: true });
fs.copyFileSync(built, dest);
console.log(`sidecar ready: ${path.relative(root, dest)}`);
