// Fails when the version a release bumps differs between the files that carry it.
// Usage: node .github/scripts/check-versions.mjs [expected version]
import { readFileSync } from "node:fs";

const read = (path) => readFileSync(new URL(`../../${path}`, import.meta.url), "utf8");

function tomlPackageVersion(text) {
  const match = /^\[package\]\s*$[\s\S]*?^version\s*=\s*"([^"]+)"/m.exec(text);
  return match?.[1];
}

function lockVersion(text, name) {
  const match = new RegExp(`^name = "${name}"\\r?\\nversion = "([^"]+)"`, "m").exec(text);
  return match?.[1];
}

const versions = {
  "package.json": JSON.parse(read("package.json")).version,
  "src-tauri/tauri.conf.json": JSON.parse(read("src-tauri/tauri.conf.json")).version,
  "src-tauri/Cargo.toml": tomlPackageVersion(read("src-tauri/Cargo.toml")),
  "src-tauri/Cargo.lock": lockVersion(read("src-tauri/Cargo.lock"), "nehapcha"),
};

const manifest = JSON.parse(read(".release-please-manifest.json"));
if (manifest["."]) versions[".release-please-manifest.json"] = manifest["."];

const expected = process.argv[2] ?? versions["package.json"];
let failed = false;
for (const [file, version] of Object.entries(versions)) {
  const ok = version === expected;
  failed ||= !ok;
  console.log(`${ok ? "ok      " : "MISMATCH"} ${file}: ${version ?? "(not found)"}`);
}
if (failed) {
  console.error(`expected every file to carry version ${expected}`);
  process.exit(1);
}
