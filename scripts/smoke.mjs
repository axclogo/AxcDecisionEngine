import { readFileSync, readdirSync } from "node:fs";
import { createHash } from "node:crypto";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import assert from "node:assert/strict";
const require = createRequire(import.meta.url);
const api = require("../dist/package/node/axc_decision_engine_wasm.js");
const root = new URL("../", import.meta.url);
const file = (name) => fileURLToPath(new URL(name, root));
const load = (name) => JSON.parse(readFileSync(file(`fixtures/${name}`), "utf8"));
const sort = (v) => Array.isArray(v) ? v.map(sort) : v && typeof v === "object" ? Object.fromEntries(Object.keys(v).sort().map(k => [k, sort(v[k])])) : v;
// Only a paused Step's top-level state is opaque. Variable records also have
// a business `state` field and must remain visible.
const clean = (v) => v && typeof v === "object" && !Array.isArray(v) && "state" in v ? { ...v, state: "<state>" } : v;
function equal(actual, expected, name) {
  if (expected?.error?.kind === "engineInput") expected = expected.error;
  if (expected?.kind === "engineInput") {
    if (actual?.error) actual = actual.error;
    assert.equal(actual?.kind, "engineInput", name);
    assert.equal(actual?.code, expected.code, name);
    assert.equal(typeof actual?.detail, "string", name);
    assert.ok(actual.detail.length, name);
    return;
  }
  if (expected && typeof expected === "object" && !Array.isArray(expected) && !("state" in expected) && actual && typeof actual === "object") {
    actual = Object.fromEntries(Object.entries(actual).filter(([k]) => k !== "state"));
  }
  assert.deepEqual(clean(sort(actual)), clean(sort(expected)), name);
}
// Driver regression: business variable states must not be normalized away.
equal({ status: "paused", requests: [], state: { opaque: true } }, { status: "paused", requests: [] }, "opaque step state");
assert.throws(() => equal({ result: { variables: [{ state: "ok" }] } }, { result: { variables: [{ state: "failed" }] } }, "variable state"), "variable state mismatch was hidden");
function errorPayload(error) {
  assert.ok(error instanceof Error, "engine errors must be Error instances");
  const parsed = JSON.parse(error.message);
  assert.equal(parsed.kind, "engineInput");
  assert.equal(error.kind, parsed.kind);
  assert.equal(error.code, parsed.code);
  assert.equal(error.detail, parsed.detail);
  assert.equal(error.message, JSON.stringify(parsed));
  return parsed;
}
function checkDependencyCompleteness(c, name) {
  const compiled = api.compile(c.set, c.host || load("host.json"), c.variables).compiled;
  const planStep = c.steps.find(step => step.op === "plan");
  const decideStep = c.steps.find(step => step.op === "decide");
  const plan = api.plan(compiled, planStep.args.eventCode, planStep.args.eventId, planStep.args.eventRecord);
  const codes = Object.fromEntries(c.variables.filter(v => v.kind === "script").map(v => [v.code, v.spec.code]));
  const decide = (input) => {
    const stubs = decideStep.scriptStubs || {};
    const queues = Object.fromEntries(Object.entries(stubs).map(([k, v]) => [k, [...v]]));
    const runtime = Object.keys(stubs).length ? (code) => {
      const variable = Object.keys(codes).find(k => codes[k] === code);
      const queue = queues[variable];
      return queue?.length ? queue.shift() : { status: "error", error: "missing stub", elapsedMs: 0 };
    } : undefined;
    return api.decide(compiled, input, runtime);
  };
  const baseline = decide(decideStep.args).result;
  assert.ok(baseline.strategies.every(s => s.conclusion !== "error"), name);
  assert.ok(baseline.variables.every(v => v.reason !== "unavailable"), name);
  for (const field of plan.fields) {
    const reduced = structuredClone(decideStep.args);
    delete reduced.snapshot.fields[field];
    const result = decide(reduced).result;
    assert.ok(result.strategies.some(s => s.conclusion === "error" && ["fieldMissing", "dependencyFailed"].includes(s.reason.code)) || result.variables.some(v => v.state === "failed"), `${name}: removed field ${field}`);
  }
  for (const sourced of plan.variables) {
    const reduced = structuredClone(decideStep.args);
    delete reduced.snapshot.variables[sourced.code];
    const variable = decide(reduced).result.variables.find(v => v.code === sourced.code);
    assert.equal(variable.state, "failed", `${name}: removed variable ${sourced.code}`);
    assert.equal(variable.reason, "unavailable");
  }
}

let basic = 0, steps = 0;
equal(api.PROTOCOL_CONSTANTS, load("constants.json"), "constants"); basic++;
if (api.PROTOCOL_VERSION !== 1) throw new Error("protocol version");
try {
  api.runVariableTests({ kind: "expression", spec: { event: null, expression: "x +", outputType: "number", tests: [] } }, load("host.json"), []);
  throw new Error("malformed CEL must fail");
} catch (error) {
  if (errorPayload(error).code !== "definitionsInvalid") throw error;
}
const utf16 = (a, b) => {
  const left = a.split("").map(character => character.charCodeAt(0));
  const right = b.split("").map(character => character.charCodeAt(0));
  for (let index = 0; index < Math.min(left.length, right.length); index++) {
    if (left[index] !== right[index]) return left[index] - right[index];
  }
  return left.length - right.length;
};
const canonical = (value) => {
  if (value === null || typeof value !== "object") return JSON.stringify(value);
  if (Array.isArray(value)) return `[${value.map(canonical).join(",")}]`;
  return `{${Object.keys(value).sort(utf16).map(key => `${JSON.stringify(key)}:${canonical(value[key])}`).join(",")}}`;
};
const numericSample = { kind: "expression", spec: { z: -0, a: 1e21, "\ue000": 1, "😀": 2, ctrl: "\u0000", del: "\u007f", tiny: 1e-7 } };
assert.equal(api.definitionHash(numericSample), createHash("sha256").update(canonical(numericSample)).digest("hex"));
const validVariable = load("variables.json")[0].def;
for (const call of [
  () => api.validateVariable(validVariable, {}, []),
  () => api.variableDependencies(validVariable, {}, []),
  () => api.strategyDependencies({}, {}, []),
  () => api.variableJsonSchema({}),
  () => api.buildCatalog({}, [], "publish", []),
  () => api.validateDecisionSet({}, {}, []),
]) {
  try { call(); throw new Error("invalid host must fail"); }
  catch (error) { assert.equal(errorPayload(error).code, "hostInvalid"); }
}
const pluginCase = load("decide/plugin-lazy.json");
const pluginCompiled = api.compile(pluginCase.set, pluginCase.host, pluginCase.variables).compiled;
const paused = api.decide(pluginCompiled, pluginCase.steps[2].args);
paused.state.input.eventRecord = {};
try {
  api.resume(pluginCompiled, paused.state, pluginCase.steps[3].replies);
  throw new Error("tampered state must fail");
} catch (error) {
  assert.equal(errorPayload(error).code, "stateMismatch");
}
for (const c of load("host-validation.json")) { equal(api.validateHost(c.host), c.issues, `host ${c.name}`); basic++; }
for (const c of load("variables.json")) { equal(api.validateVariable(c.def, c.host || load("host.json"), c.variables || []), c.issues, `variable ${c.name}`); basic++; }
for (const c of load("dependencies.json")) {
  try {
    const a = api.variableDependencies(c.def, c.host || load("host.json"), c.variables || []);
    equal(Object.fromEntries(Object.keys(c.expect).map(k => [k, a[k]])), c.expect, `deps ${c.name}`);
  } catch (error) {
    if (!c.expectError) throw error;
    equal(errorPayload(error), { kind: "engineInput", code: c.expectError, detail: error.detail }, `deps ${c.name} error`);
  }
  basic++;
}
for (const c of load("trend.json")) { const a = c.fn === "series" ? api.trendFromSeries(c.args.algorithm, c.args.points, c.args.thresholds, c.args.minTotal) : api.trendFromPeriods(c.args.current, c.args.previous, c.args.thresholds, c.args.minTotal); equal(a, c.expect, `trend ${c.name}`); basic++; }
for (const c of load("tests.json")) { const queues = Object.fromEntries(Object.entries(c.scriptStubs || {}).map(([k, v]) => [k, [...v]])); const runtime = (code) => { const q = queues[c.def.code]; const v = q?.length ? q.shift() : { status: "error", error: "missing stub", elapsedMs: 0 }; return v && !v.status ? { status: "ok", value: v, elapsedMs: 1 } : v; }; equal(api.runVariableTests(c.def, c.host || load("host.json"), c.variables || [], "scriptStubs" in c ? runtime : undefined), c.expect, `tests ${c.name}`); basic++; }
for (const name of readdirSync(file("fixtures/decide")).filter(n => n.endsWith(".json")).sort()) {
  const c = load(`decide/${name}`); let compiled, state;
  for (let i = 0; i < c.steps.length; i++) {
    const step = c.steps[i]; let out; const stubs = step.scriptStubs || {};
    const queues = Object.fromEntries(Object.entries(stubs).map(([k, v]) => [k, [...v]]));
    const codes = Object.fromEntries(c.variables.filter(v => v.kind === "script").map(v => [v.code, v.spec.code]));
    const runtime = Object.keys(stubs).length ? (code) => { const variable = Object.keys(codes).find(k => codes[k] === code); const q = queues[variable]; const v = q?.length ? q.shift() : { status: "error", error: "missing stub", elapsedMs: 0 }; return v && !v.status ? { status: "ok", value: v, elapsedMs: 1 } : v; } : undefined;
    try {
      if (step.op === "compile") out = api.compile(c.set, c.host || load("host.json"), c.variables);
      else if (step.op === "plan") out = api.plan(compiled, step.args.eventCode, step.args.eventId, step.args.eventRecord);
      else if (step.op === "decide") out = api.decide(compiled, step.args, runtime);
      else if (step.op === "resume") out = api.resume(compiled, state, step.replies, runtime);
      else throw new Error(`unknown op ${step.op}`);
    } catch (error) { out = { error: errorPayload(error) }; }
    if (step.expect) {
      if (step.op === "compile") {
        const expected = Object.fromEntries(Object.keys(step.expect).map(k => [k, out[k]]));
        equal(expected, step.expect, `${name} step ${i}`);
      } else equal(out, step.expect, `${name} step ${i}`);
    }
    compiled = compiled || out.compiled; state = out.state || state; steps++;
  }
  if (c.dependencyCompleteness) checkDependencyCompleteness(c, name);
  console.log(`PASS decide/${name}`);
}
console.log(`WASM smoke: ${basic} basic cases, ${steps} decision steps passed`);
