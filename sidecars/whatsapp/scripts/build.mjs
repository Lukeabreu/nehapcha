import { readFileSync } from "node:fs";
import { build } from "esbuild";

const { version } = JSON.parse(readFileSync(new URL("../package.json", import.meta.url), "utf8"));

// baileys-core reads its WASM from files beside its entry point, which a single-file bundle or SEA does not have.
// Inline both variants as base64 so the artifact is self-contained.
const embedBaileysCoreWasm = {
  name: "embed-baileys-core-wasm",
  setup(b) {
    b.onLoad({ filter: /baileys-core[\\/]dist[\\/]index\.js$/ }, (args) => {
      let source = readFileSync(args.path, "utf8");
      for (const variant of ["simd", "nosimd"]) {
        const needle = `new URL("./wasm/${variant}.wasm", import.meta.url)`;
        if (!source.includes(needle)) throw new Error(`baileys-core layout changed: ${needle} not found`);
        const wasm = readFileSync(new URL(`./wasm/${variant}.wasm`, `file://${args.path}`));
        source = source.replace(needle, `Buffer.from("${wasm.toString("base64")}", "base64")`);
      }
      const read = "return readFileSync(location);";
      if (!source.includes(read)) throw new Error("baileys-core layout changed: readWasm not found");
      source = source.replace(read, "return Buffer.isBuffer(location) ? location : readFileSync(location);");
      return { contents: source, loader: "js" };
    });
  },
};

await build({
  entryPoints: ["src/index.ts"],
  outfile: "dist/whatsapp-sidecar.cjs",
  bundle: true,
  platform: "node",
  format: "cjs",
  target: "node22",
  minify: false,
  legalComments: "none",
  define: { __SIDECAR_VERSION__: JSON.stringify(version) },
  plugins: [embedBaileysCoreWasm],
  logLevel: "warning",
});
