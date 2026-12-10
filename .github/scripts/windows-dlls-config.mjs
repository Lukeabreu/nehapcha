// Writes a Tauri config that installs the OpenCV DLL and the Visual C++ runtime it imports next to
// the app's executable, where Windows looks for DLLs first. Without them the installed app does not
// start on a machine that lacks OpenCV or the Visual C++ Redistributable.
// Usage: node windows-dlls-config.mjs <output.json>   (needs OPENCV_DLL in the environment)
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";

const output = process.argv[2];
const opencvDll = process.env.OPENCV_DLL;
if (!output || !opencvDll) throw new Error("usage: OPENCV_DLL=<dll> node windows-dlls-config.mjs <output.json>");
if (!existsSync(opencvDll)) throw new Error(`OpenCV DLL not found: ${opencvDll}`);

// The DLLs opencv_world imports from the Visual C++ runtime (checked with objdump -p).
const crtDlls = ["concrt140.dll", "msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"];

const vswhere = join(process.env["ProgramFiles(x86)"] ?? "C:\\Program Files (x86)", "Microsoft Visual Studio", "Installer", "vswhere.exe");
const vs = execFileSync(vswhere, ["-latest", "-products", "*", "-property", "installationPath"], { encoding: "utf8" }).trim();
const redist = join(vs, "VC", "Redist", "MSVC");
const crtDir = readdirSync(redist)
  .filter((version) => /^\d+\./.test(version))
  .sort((a, b) => a.localeCompare(b, undefined, { numeric: true }))
  .reverse()
  .map((version) => join(redist, version, "x64"))
  .flatMap((dir) => (existsSync(dir) ? readdirSync(dir).filter((name) => /^Microsoft\.VC\d+\.CRT$/.test(name)).map((name) => join(dir, name)) : []))
  .find((dir) => crtDlls.every((dll) => existsSync(join(dir, dll))));
if (!crtDir) throw new Error(`no Visual C++ runtime folder with ${crtDlls.join(", ")} under ${redist}`);

const resources = { [opencvDll]: basename(opencvDll) };
for (const dll of crtDlls) resources[join(crtDir, dll)] = dll;

writeFileSync(output, JSON.stringify({ bundle: { resources } }, null, 2));
console.log(`wrote ${output}`);
console.log(JSON.stringify(resources, null, 2));
