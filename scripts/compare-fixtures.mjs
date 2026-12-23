import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync, readdirSync } from "node:fs";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const api = require("../dist/package/node/axc_decision_engine_wasm.js");
const root = new URL("../", import.meta.url);
const file = (name) => fileURLToPath(new URL(name, root));
const load = (name) => JSON.parse(readFileSync(file(`fixtures/${name}`), "utf8"));
const utf16 = (a, b) => {
  const left = a.split("").map(character => character.charCodeAt(0));
  const right = b.split("").map(character => character.charCodeAt(0));
  for (let index = 0; index < Math.min(left.length, right.length); index++) {
    if (left[index] !== right[index]) return left[index] - right[index];
  }
  return left.length - right.length;
};
function canonical(value) {
  if (value === null || typeof value !== "object") return JSON.stringify(value);
  if (Array.isArray(value)) return `[${value.map(canonical).join(",")}]`;
  return `{${Object.keys(value).sort(utf16).map(key => `${JSON.stringify(key)}:${canonical(value[key])}`).join(",")}}`;
}
function payload(error) {
  assert.ok(error instanceof Error);
  return JSON.parse(error.message);
}
const records = [];
for (const name of readdirSync(file("fixtures/decide")).filter(name => name.endsWith(".json")).sort()) {
  const c = load(`decide/${name}`);
  let compiled;
  let state;
  for (let index = 0; index < c.steps.length; index++) {
    const step = c.steps[index];
    const stubs = step.scriptStubs || {};
    const queues = Object.fromEntries(Object.entries(stubs).map(([key, value]) => [key, [...value]]));
    const codes = Object.fromEntries(c.variables.filter(v => v.kind === "script").map(v => [v.code, v.spec.code]));
    const runtime = Object.keys(stubs).length ? (code) => {
      const variable = Object.keys(codes).find(key => codes[key] === code);
      const queue = queues[variable];
      return queue?.length ? queue.shift() : { status: "error", error: "missing stub", elapsedMs: 0 };
    } : undefined;
    let out;
    try {
      if (step.op === "compile") out = api.compile(c.set, c.host || load("host.json"), c.variables);
      else if (step.op === "plan") out = api.plan(compiled, step.args.eventCode, step.args.eventId, step.args.eventRecord);
      else if (step.op === "decide") out = api.decide(compiled, step.args, runtime);
      else if (step.op === "resume") out = api.resume(compiled, state, step.replies, runtime);
      else throw new Error(`unknown op ${step.op}`);
    } catch (error) {
      out = { error: payload(error) };
    }
    compiled ||= out.compiled;
    state = out.state || state;
    if (out && typeof out === "object" && !Array.isArray(out)) {
      out = Object.fromEntries(Object.entries(out).filter(([key]) => key !== "state"));
    }
    records.push({ name, step: index, op: step.op, output: out });
  }
}
const python = JSON.parse(execFileSync(process.env.PYTHON || ".venv/bin/python", ["scripts/dump_fixture_outputs.py"], { cwd: file(""), encoding: "utf8", maxBuffer: 64 * 1024 * 1024 }));
assert.equal(records.length, python.length, "fixture step count differs");
for (let index = 0; index < records.length; index++) {
  assert.equal(canonical(records[index]), canonical(python[index]), `JCS mismatch at ${records[index].name} step ${records[index].step}`);
}
console.log(`Python/WASM JCS byte comparison passed (${records.length} steps)`);
