import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import Ajv2020 from "ajv/dist/2020.js";

const require = createRequire(import.meta.url);
const api = require("../dist/package/node/axc_decision_engine_wasm.js");
const load = (name) => JSON.parse(readFileSync(new URL(`../fixtures/${name}`, import.meta.url), "utf8"));
const ajv = new Ajv2020({ allErrors: true, strict: false });
const validators = new Map();
const validatorFor = (host) => {
  const key = JSON.stringify(host);
  if (!validators.has(key)) {
    const schema = api.variableJsonSchema(host);
    assert.ok(ajv.validateSchema(schema), JSON.stringify(ajv.errors));
    validators.set(key, ajv.compile(schema));
  }
  return validators.get(key);
};
const host = load("host.json");
const validate = validatorFor(host);
let valid = 0;
for (const fixture of load("variables.json")) {
  if (fixture.issues.length !== 0) continue;
  const check = validatorFor(fixture.host ?? host);
  assert.ok(check(fixture.def), `${fixture.name}: ${JSON.stringify(check.errors)}`);
  valid++;
}
assert.ok(valid >= 5);
const aggregate = load("variables.json").find((fixture) => fixture.name === "valid-aggregate").def;
const invalid = structuredClone(aggregate);
invalid.spec.target = null;
assert.equal(validate(invalid), false, "forbidden null target must not validate");
// The schema must accept exactly the aggregate targets the engine accepts.
const full = load("variables.json").find((fixture) => fixture.name === "max-number-date-datetime-valid");
const fullValidate = validatorFor(full.host);
let combinations = 0;
for (const fn of Object.keys(full.host.aggregations)) {
  for (const field of Object.keys(full.host.fields)) {
    const def = structuredClone(full.def);
    def.spec.function = fn;
    if (full.host.aggregations[fn].targetTypes === null) delete def.spec.target;
    else def.spec.target = field;
    if (fn === "top_n") def.spec.topN = full.host.aggregations.top_n.topN.min;
    const engineAccepts = api.validateVariable(def, full.host, []).length === 0;
    assert.equal(fullValidate(def), engineAccepts, `schema/engine disagree on ${fn}(${field})`);
    combinations++;
  }
}
console.log(`JSON Schema 2020-12 smoke passed (${valid} valid fixtures, ${combinations} aggregate target combinations)`);
