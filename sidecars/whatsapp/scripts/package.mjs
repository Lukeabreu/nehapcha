// Builds a Node single-executable (SEA) for the current platform into src-tauri/binaries,
// named whatsapp-sidecar-<target-triple>[.exe] as Tauri's externalBin expects.
import { execFileSync } from "node:child_process";
import { copyFileSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const outDir = resolve(root, "../../src-tauri/binaries");
const work = join(root, "dist", "sea");

function hostTriple() {
  const out = execFileSync("rustc", ["-vV"], { encoding: "utf8" });
  const match = /^host: (.+)$/m.exec(out);
  if (!match) throw new Error("could not read host triple from rustc -vV");
  return match[1];
}

const triple = process.argv[2] ?? hostTriple();
const windows = triple.includes("windows");
const hostIsWindows = process.platform === "win32";
if (windows !== hostIsWindows) {
  throw new Error(`cannot build ${triple} on ${process.platform}: Node SEA injects into the host's own node binary`);
}

execFileSync(process.execPath, [join(root, "scripts/build.mjs")], { stdio: "inherit" });

rmSync(work, { recursive: true, force: true });
mkdirSync(work, { recursive: true });
mkdirSync(outDir, { recursive: true });

const config = join(work, "sea-config.json");
const blob = join(work, "sea-prep.blob");
writeFileSync(
  config,
  JSON.stringify({
    main: join(root, "dist/whatsapp-sidecar.cjs"),
    output: blob,
    disableExperimentalSEAWarning: true,
    useCodeCache: false,
  }),
);
execFileSync(process.execPath, ["--experimental-sea-config", config], { stdio: "inherit" });

const target = join(outDir, `whatsapp-sidecar-${triple}${windows ? ".exe" : ""}`);
copyFileSync(process.execPath, target);

if (process.platform === "darwin") {
  execFileSync("codesign", ["--remove-signature", target], { stdio: "inherit" });
}

const postject = join(root, "node_modules/postject/dist/cli.js");
const args = [postject, target, "NODE_SEA_BLOB", blob, "--sentinel-fuse", "NODE_SEA_FUSE_fce680ab2cc467b6e072b8b5df1996b2"];
if (process.platform === "darwin") args.push("--macho-segment-name", "NODE_SEA");
execFileSync(process.execPath, args, { stdio: "inherit" });

if (process.platform === "darwin") {
  execFileSync("codesign", ["--sign", "-", target], { stdio: "inherit" });
}

console.log(`wrote ${target}`);
