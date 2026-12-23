import { copyFileSync, readFileSync, writeFileSync } from "node:fs";

const marker = "// __axc_protocol_constants__";
for (const target of ["bundler", "web", "node"]) {
  const base = new URL(`../dist/${target}/`, import.meta.url);
  const jsPath = new URL("axc_decision_engine_wasm.js", base);
  let source = readFileSync(jsPath, "utf8");
  source = source.split(`${marker}\n`)[0];
  if (target === "node") {
    source += `\n${marker}\nexports.PROTOCOL_VERSION = protocolVersion();\nexports.PROTOCOL_CONSTANTS = protocolConstants();\n`;
  } else {
    source += `\n${marker}\nexport const PROTOCOL_VERSION = protocolVersion();\nexport const PROTOCOL_CONSTANTS = protocolConstants();\n`;
  }
  writeFileSync(jsPath, source);
  copyFileSync(new URL("../crates/axc-decision-engine-wasm/types.d.ts", import.meta.url), new URL("axc_decision_engine_wasm.d.ts", base));
}
