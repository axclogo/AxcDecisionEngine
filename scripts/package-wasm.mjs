import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
const base = new URL("../dist/package/", import.meta.url);
const source = new URL("../dist/", import.meta.url);
const cargo = readFileSync(new URL("../Cargo.toml", import.meta.url), "utf8");
const version = cargo.match(/^version = "([^"]+)"$/m)?.[1];
if (!version) throw new Error("Cannot determine workspace version");
mkdirSync(base, { recursive: true });
const manifest = {
  name: "@axclogo/decision-engine", version, description: "Deterministic WebAssembly decision engine",
  license: "MIT", type: "module", main: "axc_decision_engine_wasm.js",
  types: "axc_decision_engine_wasm.d.ts", repository: { type: "git", url: "git+https://github.com/axclogo/AxcDecisionEngine.git" },
  files: ["*.js", "*.wasm", "*.d.ts", "web/", "node/", "README.md", "LICENSE"],
  exports: {
    ".": { types: "./axc_decision_engine_wasm.d.ts", import: "./axc_decision_engine_wasm.js", default: "./axc_decision_engine_wasm.js" },
    "./web": { types: "./web/axc_decision_engine_wasm.d.ts", import: "./web/axc_decision_engine_wasm.js", default: "./web/axc_decision_engine_wasm.js" },
    "./web/axc_decision_engine_wasm_bg.wasm": "./web/axc_decision_engine_wasm_bg.wasm",
    "./node": { types: "./node/axc_decision_engine_wasm.d.ts", require: "./node/axc_decision_engine_wasm.js", default: "./node/axc_decision_engine_wasm.js" },
    "./package.json": "./package.json",
  }, publishConfig: { access: "public", registry: "https://registry.npmjs.org" },
};
for (const target of ["web", "node"]) {
  mkdirSync(new URL(`${target}/`, base), { recursive: true });
  for (const file of ["axc_decision_engine_wasm.js", "axc_decision_engine_wasm.d.ts", "axc_decision_engine_wasm_bg.wasm"])
    copyFileSync(new URL(`${target}/${file}`, source), new URL(`${target}/${file}`, base));
  writeFileSync(new URL(`${target}/package.json`, base), JSON.stringify({ type: target === "web" ? "module" : "commonjs", main: "axc_decision_engine_wasm.js", types: "axc_decision_engine_wasm.d.ts" }, null, 2) + "\n");
}
for (const file of ["axc_decision_engine_wasm.js", "axc_decision_engine_wasm_bg.js", "axc_decision_engine_wasm.d.ts", "axc_decision_engine_wasm_bg.wasm"])
  copyFileSync(new URL(`bundler/${file}`, source), new URL(file, base));
copyFileSync(new URL("../LICENSE", import.meta.url), new URL("LICENSE", base));
copyFileSync(new URL("../README.md", import.meta.url), new URL("README.md", base));
copyFileSync(new URL("../crates/axc-decision-engine-wasm/types.d.ts", import.meta.url), new URL("protocol.d.ts", base));
manifest.exports["./protocol"] = { types: "./protocol.d.ts", default: "./protocol.d.ts" };
writeFileSync(new URL("package.json", base), JSON.stringify(manifest, null, 2) + "\n");
