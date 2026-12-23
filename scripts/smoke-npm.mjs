import { execFileSync } from "node:child_process";
import { mkdtempSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
const pkg = new URL("../dist/package/", import.meta.url);
const tarball = readdirSync(pkg).find(n => /^axclogo-decision-engine-.*\.tgz$/.test(n));
if (!tarball) throw new Error("missing npm tarball");
const temp = mkdtempSync(join(tmpdir(), "axc-decision-engine-"));
try {
  writeFileSync(join(temp, "package.json"), JSON.stringify({ private: true, type: "module" }));
  execFileSync("npm", ["install", "--ignore-scripts", "--no-audit", "--no-fund", new URL(tarball, pkg).pathname], { cwd: temp, stdio: "inherit" });
  writeFileSync(join(temp, "smoke.mjs"), `import { PROTOCOL_VERSION, PROTOCOL_CONSTANTS, validateHost } from "@axclogo/decision-engine/node";\nif (PROTOCOL_VERSION !== 1) throw new Error("protocol version");\nif (PROTOCOL_CONSTANTS.timeUnits[0] !== "second") throw new Error("protocol constants");\nif (!Array.isArray(validateHost({}))) throw new Error("validateHost");\nconsole.log("npm clean-install smoke passed");\n`);
  execFileSync("node", ["smoke.mjs"], { cwd: temp, stdio: "inherit" });
} finally { rmSync(temp, { recursive: true, force: true }); }
