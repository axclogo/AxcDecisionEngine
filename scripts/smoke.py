#!/usr/bin/env python3
import sys
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import axc_decision_engine as api
from scripts.fixture_runtime import load, run_basic_fixtures, run_decide_fixtures

basic = run_basic_fixtures(api, verbose=True)
try:
    api.run_variable_tests({"kind": "expression", "spec": {"event": None, "expression": "x +", "outputType": "number", "tests": []}}, load("host.json"), [])
    raise AssertionError("malformed CEL must fail")
except api.EngineInputError as error:
    assert isinstance(error, ValueError)
    assert error.kind == "engineInput"
    assert error.code == "definitionsInvalid"
    assert isinstance(error.detail, str) and error.detail

huge = {"kind": "expression", "spec": {"value": 2**64}}
assert api.definition_hash(huge) == api.definition_hash({"kind": "expression", "spec": {"value": float(2**64)}})
valid = load("variables.json")[0]["def"]
for call in [
    lambda: api.validate_variable(valid, {}, []),
    lambda: api.variable_dependencies(valid, {}, []),
    lambda: api.strategy_dependencies({}, {}, []),
    lambda: api.variable_json_schema({}),
    lambda: api.build_catalog({}, [], "publish", []),
    lambda: api.validate_decision_set({}, {}, []),
]:
    try:
        call()
        raise AssertionError("invalid host must fail")
    except api.EngineInputError as error:
        assert error.kind == "engineInput" and error.code == "hostInvalid" and error.detail

plugin_case = load("decide/plugin-lazy.json")
plugin_compiled = api.compile(plugin_case["set"], plugin_case["host"], plugin_case["variables"])["compiled"]
paused = api.decide(plugin_compiled, plugin_case["steps"][2]["args"])
tampered_state = paused["state"]
tampered_state["input"]["eventRecord"] = {}
try:
    api.resume(plugin_compiled, tampered_state, plugin_case["steps"][3]["replies"])
    raise AssertionError("tampered state must fail")
except api.EngineInputError as error:
    assert error.code == "stateMismatch"

steps = run_decide_fixtures(api, verbose=True)
print(f"Python smoke: {basic} basic cases, {steps} decision steps passed")
