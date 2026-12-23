import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
const require = createRequire(import.meta.url);
const api = require("../dist/package/node/axc_decision_engine_wasm.js");
const load = (name) => JSON.parse(readFileSync(new URL(`../fixtures/${name}`, import.meta.url), "utf8"));
let state = 0x5eed;
const next = () => (state = (Math.imul(state, 1664525) + 1013904223) >>> 0);
const pick = (values) => values[next() % values.length];
const host = load("host.json");
const fixture = load("decide/merge-count.json");
const definition = fixture.variables[0];
const strategy = fixture.set.strategies[0];
const decisionSet = fixture.set;
const compiled = api.compile(decisionSet, host, fixture.variables).compiled;
const inputValue = fixture.steps[2].args;
const clone = (value) => JSON.parse(JSON.stringify(value));
function value(depth = 0) {
  if (depth > 2 || next() % 3 === 0) return pick([null, true, false, next() % 1000, next() / 1000, "", "x"]);
  if (next() % 2) return Array.from({ length: next() % 4 }, () => value(depth + 1));
  return Object.fromEntries(Array.from({ length: next() % 4 }, (_, index) => [`k${index}`, value(depth + 1)]));
}
function mutate(target) {
  if (next() % 3 === 0) return value();
  if (target && typeof target === "object" && !Array.isArray(target)) {
    const keys = Object.keys(target);
    if (keys.length) target[pick(keys)] = mutate(target[pick(keys)]);
  } else if (Array.isArray(target) && target.length) {
    target[next() % target.length] = mutate(target[next() % target.length]);
  } else return value();
  return target;
}
for (let round = 0; round < 150; round++) {
  const h = clone(host), d = clone(definition), s = clone(decisionSet), c = clone(compiled), i = clone(inputValue), st = clone(strategy);
  for (const target of [h, d, s, c, i, st]) if (next() % 2) mutate(target);
  const calls = [
    () => api.validateHost(h), () => api.validateVariable(d, h, fixture.variables),
    () => api.variableDependencies(d, h, fixture.variables), () => api.strategyDependencies(st, h, fixture.variables),
    () => api.variableJsonSchema(h), () => api.buildCatalog(h, fixture.variables, "publish", []),
    () => api.validateDecisionSet(s, h, fixture.variables), () => api.compile(s, h, fixture.variables),
    () => api.plan(c, "publish", "evt", {}), () => api.decide(c, i), () => api.resume(c, {}, []),
    () => api.runVariableTests(d, h, fixture.variables), () => api.defaultMaxLag(d), () => api.definitionHash(d),
    () => api.trendFromSeries("mom", [], {}, 0), () => api.trendFromPeriods(0, 0, {}, 0),
  ];
  for (const call of calls) {
    try { call(); } catch (error) { if (!(error instanceof Error)) throw error; }
  }
}
console.log("WASM randomized public-API smoke passed (150 rounds)");
