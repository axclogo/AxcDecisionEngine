// Appends PROTOCOL_VERSION / PROTOCOL_CONSTANTS to every wasm-pack target and
// installs the hand-written declarations. Values come from the Rust core via the
// node build (which instantiates synchronously) and are written as literals, so
// importing the web/bundler entries never calls into WASM before it is initialized.
import { readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
const marker = "// __axc_protocol_constants__";
const dist = new URL("../dist/", import.meta.url);
const node = createRequire(import.meta.url)(new URL("node/axc_decision_engine_wasm.js", dist).pathname);
const version = JSON.stringify(node.protocolVersion());
const constants = JSON.stringify(node.protocolConstants());
const types = readFileSync(new URL("../crates/axc-decision-engine-wasm/types.d.ts", import.meta.url), "utf8");
for (const target of ["bundler", "web", "node"]) {
  const jsPath = new URL(`${target}/axc_decision_engine_wasm.js`, dist);
  const source = readFileSync(jsPath, "utf8").split(`${marker}\n`)[0];
  const exports = target === "node"
    ? `exports.PROTOCOL_VERSION = ${version};\nexports.PROTOCOL_CONSTANTS = ${constants};\n`
    : `export const PROTOCOL_VERSION = ${version};\nexport const PROTOCOL_CONSTANTS = ${constants};\n`;
  writeFileSync(jsPath, `${source}${marker}\n${exports}`);
  const dtsPath = new URL(`${target}/axc_decision_engine_wasm.d.ts`, dist);
  let dts = types;
  if (target === "web") {
    // Keep wasm-pack's generated initializer declarations (default init, initSync).
    const generated = readFileSync(dtsPath, "utf8");
    const start = generated.indexOf("export type InitInput");
    if (start < 0) throw new Error("web declarations lack wasm-pack init exports");
    dts += `\n${generated.slice(start)}`;
  }
  writeFileSync(dtsPath, dts);
}
