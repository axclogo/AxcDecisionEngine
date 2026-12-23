"""Shared JSON-fixture driver for Python and WASM smoke tests."""
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def load(name):
    return json.loads((ROOT / "fixtures" / name).read_text())


def canonical(value):
    if isinstance(value, dict):
        return "{" + ",".join(json.dumps(k, ensure_ascii=False) + ":" + canonical(value[k]) for k in sorted(value, key=lambda s: s.encode("utf-16-be"))) + "}"
    if isinstance(value, list):
        return "[" + ",".join(canonical(v) for v in value) + "]"
    if isinstance(value, float):
        if value == 0:
            return "0"
        if value.is_integer() and abs(value) < 1e21:
            return str(int(value))
        text = repr(value)
        if "e" in text or "E" in text:
            from decimal import Decimal
            number = Decimal(text)
            adjusted = number.adjusted()
            if -6 <= adjusted < 21:
                return format(number, "f")
            mantissa, exponent = format(number.normalize(), "e").split("e")
            return f"{mantissa}e{int(exponent):+d}"
        return text
    return json.dumps(value, ensure_ascii=False, separators=(",", ":"), sort_keys=True)


def strip_state(value):
    """Only a paused Step's top-level state is opaque.

    Variable records also have a business `state` field and must remain visible.
    """
    if isinstance(value, dict) and "state" in value:
        return {**value, "state": "<state>"}
    return value


def equal(actual, expected, path="root"):
    if isinstance(expected, dict) and isinstance(expected.get("error"), dict) and expected["error"].get("kind") == "engineInput":
        expected = expected["error"]
    if isinstance(expected, dict) and expected.get("kind") == "engineInput":
        if isinstance(actual, dict) and "error" in actual:
            actual = actual["error"]
        assert isinstance(actual, dict) and actual.get("kind") == "engineInput", f"{path}: expected engineInput, got {actual!r}"
        assert actual.get("code") == expected.get("code"), f"{path}: error code mismatch: {actual!r}"
        assert isinstance(actual.get("detail"), str) and actual["detail"], f"{path}: missing error detail"
        return
    if isinstance(expected, dict) and "state" not in expected and isinstance(actual, dict):
        actual = {k: v for k, v in actual.items() if k != "state"}
    actual, expected = strip_state(actual), strip_state(expected)
    if canonical(actual) != canonical(expected):
        raise AssertionError(f"{path}\nexpected: {canonical(expected)}\nactual:   {canonical(actual)}")


def script_runtime(queues, calls, code_map=None):
    def run(code, inputs, timeout_ms):
        calls.append({"code": code, "input": inputs, "timeoutMs": timeout_ms})
        variable = next((name for name, source in (code_map or {}).items() if source == code), None)
        queue = queues.get(variable, [])
        value = queue.pop(0) if queue else {"status": "error", "error": "missing stub", "elapsedMs": 0}
        if isinstance(value, dict) and "status" not in value:
            value = {"status": "ok", "value": value, "elapsedMs": 1}
        return value
    return run


def run_step(api, case, step, compiled, state, calls):
    stubs = step.get("scriptStubs", {})
    op = step["op"]
    code_map = {v.get("code"): v.get("spec", {}).get("code") for v in case.get("variables", []) if v.get("kind") == "script"}
    runtime = script_runtime({k: list(v) for k, v in stubs.items()}, calls, code_map) if stubs else None
    if op == "compile":
        out = api.compile(case["set"], case.get("host") or load("host.json"), case["variables"])
        return out, out.get("compiled"), None
    if op == "plan":
        args = step["args"]
        try:
            return api.plan(compiled, args["eventCode"], args["eventId"], args["eventRecord"]), compiled, state
        except ValueError as error:
            import json
            return {"error": json.loads(str(error))}, compiled, state
    if op == "decide":
        args = dict(step["args"])
        try:
            out = api.decide(compiled, args, runtime) if runtime else api.decide(compiled, args)
        except ValueError as error:
            import json
            return {"error": json.loads(str(error))}, compiled, state
        return out, compiled, out.get("state", state)
    if op == "resume":
        try:
            out = api.resume(compiled, state, step["replies"], runtime) if runtime else api.resume(compiled, state, step["replies"])
        except ValueError as error:
            import json
            return {"error": json.loads(str(error))}, compiled, state
        return out, compiled, out.get("state", state)
    raise AssertionError(f"unknown op {op}")


def run_decide_fixtures(api, verbose=False):
    count = 0
    for file in sorted((ROOT / "fixtures" / "decide").glob("*.json")):
        case = json.loads(file.read_text())
        compiled = state = None
        for index, step in enumerate(case["steps"]):
            out, compiled, state = run_step(api, case, step, compiled, state, [])
            if "expect" in step:
                expected = step["expect"]
                if step["op"] == "compile":
                    expected = {k: out[k] for k in expected if k in out}
                equal(out if step["op"] != "compile" else {k: out[k] for k in expected}, expected, f"{file.name} step {index} ({step['op']})")
            count += 1
        if case.get("dependencyCompleteness"):
            check_dependency_completeness(api, case, file.name)
        if verbose:
            print(f"PASS decide/{file.name}")
    return count


def check_dependency_completeness(api, case, name):
    compiled = api.compile(case["set"], case.get("host") or load("host.json"), case["variables"])["compiled"]
    plan_step = next(step for step in case["steps"] if step["op"] == "plan")
    decide_step = next(step for step in case["steps"] if step["op"] == "decide")
    plan = api.plan(compiled, plan_step["args"]["eventCode"], plan_step["args"]["eventId"], plan_step["args"]["eventRecord"])
    code_map = {v.get("code"): v.get("spec", {}).get("code") for v in case.get("variables", []) if v.get("kind") == "script"}

    def decide(value):
        stubs = decide_step.get("scriptStubs", {})
        runtime = script_runtime({k: list(v) for k, v in stubs.items()}, [], code_map) if stubs else None
        return api.decide(compiled, value, runtime) if runtime else api.decide(compiled, value)

    baseline = decide(decide_step["args"])
    assert all(s["conclusion"] != "error" for s in baseline["result"]["strategies"]), name
    assert all(v["reason"] != "unavailable" for v in baseline["result"]["variables"]), name
    for field in plan["fields"]:
        reduced = json.loads(json.dumps(decide_step["args"]))
        reduced["snapshot"]["fields"].pop(field, None)
        result = decide(reduced)["result"]
        assert any(s["conclusion"] == "error" and s["reason"]["code"] in ("fieldMissing", "dependencyFailed") for s in result["strategies"]) or any(v["state"] == "failed" for v in result["variables"]), f"{name}: removed field {field}"
    for sourced in plan["variables"]:
        reduced = json.loads(json.dumps(decide_step["args"]))
        reduced["snapshot"]["variables"].pop(sourced["code"], None)
        variable = next(v for v in decide(reduced)["result"]["variables"] if v["code"] == sourced["code"])
        assert variable["state"] == "failed" and variable["reason"] == "unavailable", f"{name}: removed variable {sourced['code']}"


def run_basic_fixtures(api, verbose=False):
    constants = load("constants.json")
    equal(api.PROTOCOL_CONSTANTS, constants, "constants.json")
    count = 1
    for case in load("host-validation.json"):
        equal(api.validate_host(case["host"]), case["issues"], f"host-validation {case['name']}")
        count += 1
    default_host = load("host.json")
    for case in load("variables.json"):
        equal(api.validate_variable(case["def"], case.get("host") or default_host, case.get("variables", [])), case["issues"], f"variables {case['name']}")
        count += 1
    for case in load("dependencies.json"):
        expect = case["expect"]
        try:
            actual = api.variable_dependencies(case["def"], case.get("host") or default_host, case.get("variables", []))
        except ValueError as error:
            import json
            if "expectError" not in case:
                raise
            payload = json.loads(str(error))
            equal(payload, {"kind": "engineInput", "code": case["expectError"], "detail": payload.get("detail", "error")}, f"dependencies {case['name']} error")
        else:
            equal({k: actual[k] for k in expect}, expect, f"dependencies {case['name']}")
        count += 1
    for case in load("trend.json"):
        if case["fn"] == "series":
            args = case["args"]
            actual = api.trend_from_series(args["algorithm"], args["points"], args["thresholds"], args["minTotal"])
        else:
            args = case["args"]
            actual = api.trend_from_periods(args["current"], args["previous"], args["thresholds"], args["minTotal"])
        equal(actual, case["expect"], f"trend {case['name']}")
        count += 1
    for case in load("tests.json"):
        queues = {k: list(v) for k, v in case.get("scriptStubs", {}).items()}
        runtime = script_runtime(queues, [], {case["def"]["code"]: case["def"]["spec"]["code"]}) if "scriptStubs" in case else None
        actual = api.run_variable_tests(case["def"], case.get("host") or default_host, case.get("variables", []), runtime)
        equal(actual, case["expect"], f"tests {case['name']}")
        count += 1
    return count
