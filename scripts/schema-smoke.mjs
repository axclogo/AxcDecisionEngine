import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import Ajv2020 from "ajv/dist/2020.js";

const require = createRequire(import.meta.url);
const api = require("../dist/package/node/axc_decision_engine_wasm.js");
const load = (name) => JSON.parse(readFileSync(new URL(`../fixtures/${name}`, import.meta.url), "utf8"));
const host = load("host.json");
const schema = api.variableJsonSchema(host);
const ajv = new Ajv2020({ allErrors: true, strict: false });
assert.ok(ajv.validateSchema(schema), JSON.stringify(ajv.errors));
const validate = ajv.compile(schema);
let valid = 0;
for (const fixture of load("variables.json")) {
  if (fixture.issues.length !== 0) continue;
  assert.ok(validate(fixture.def), `${fixture.name}: ${JSON.stringify(validate.errors)}`);
  valid++;
}
assert.ok(valid >= 5);
const aggregate = load("variables.json").find((fixture) => fixture.name === "valid-aggregate").def;
const invalid = structuredClone(aggregate);
invalid.spec.target = null;
assert.equal(validate(invalid), false, "forbidden null target must not validate");
console.log(`JSON Schema 2020-12 smoke passed (${valid} valid fixtures)`);
