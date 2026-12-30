import { execFileSync } from "node:child_process";
import { mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
const pkg = new URL("../dist/package/", import.meta.url);
const tarball = readdirSync(pkg).find(n => /^axclogo-decision-engine-.*\.tgz$/.test(n));
if (!tarball) throw new Error("missing npm tarball");
const temp = mkdtempSync(join(tmpdir(), "axc-decision-engine-"));
const check = entry => `if (${entry}.PROTOCOL_VERSION !== 1) throw new Error("protocol version");
if (${entry}.PROTOCOL_CONSTANTS.timeUnits[0] !== "second") throw new Error("protocol constants");
if (!Array.isArray(${entry}.validateHost({}))) throw new Error("validateHost");
`;
const smokes = {
  // node target: CommonJS, instantiates synchronously.
  "node.mjs": `import * as node from "@axclogo/decision-engine/node";\n${check("node")}`,
  // web target: importing must not touch WASM; calls work after initSync.
  "web.mjs": `import { readFileSync } from "node:fs";
import * as web from "@axclogo/decision-engine/web";
import initEngine, { initSync } from "@axclogo/decision-engine/web";
if (web.PROTOCOL_VERSION !== 1 || typeof initEngine !== "function") throw new Error("web exports before init");
initSync({ module: readFileSync(new URL(import.meta.resolve("@axclogo/decision-engine/web/axc_decision_engine_wasm_bg.wasm"))) });
${check("web")}`,
  // bundler target (package root): ESM-integrated WASM, as webpack/vite load it.
  "bundler.mjs": `import * as root from "@axclogo/decision-engine";\n${check("root")}`,
  "web-types.ts": `import initEngine, { initSync, PROTOCOL_VERSION, decide, type InitOutput } from "@axclogo/decision-engine/web";
const version: 1 = PROTOCOL_VERSION;
const ready: Promise<InitOutput> = initEngine();
const sync: InitOutput = initSync({ module: new Uint8Array() });
void [version, ready, sync, decide];
`,
};
try {
  writeFileSync(join(temp, "package.json"), JSON.stringify({ private: true, type: "module" }));
  execFileSync("npm", ["install", "--ignore-scripts", "--no-audit", "--no-fund", new URL(tarball, pkg).pathname], { cwd: temp, stdio: "inherit" });
  for (const [name, source] of Object.entries(smokes)) writeFileSync(join(temp, name), source);
  execFileSync("node", ["node.mjs"], { cwd: temp, stdio: "inherit" });
  execFileSync("node", ["web.mjs"], { cwd: temp, stdio: "inherit" });
  execFileSync("node", ["--experimental-wasm-modules", "bundler.mjs"], { cwd: temp, stdio: "inherit" });
  const tsc = new URL("../node_modules/typescript/bin/tsc", import.meta.url).pathname;
  execFileSync("node", [tsc, "--strict", "--noEmit", "--module", "nodenext", "--moduleResolution", "nodenext", "--target", "ES2022", "--lib", "ES2022,DOM", "web-types.ts"], { cwd: temp, stdio: "inherit" });
  console.log("npm clean-install smoke passed (node, web, bundler entries and web init types)");
} finally { rmSync(temp, { recursive: true, force: true }); }
