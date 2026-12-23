#!/usr/bin/env python3
import json
import random
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import axc_decision_engine as engine
from scripts.fixture_runtime import load

rng = random.Random(0x5EED)
host = load("host.json")
case = load("decide/merge-count.json")
definition = case["variables"][0]
strategy = case["set"]["strategies"][0]
decision_set = case["set"]
compiled = engine.compile(decision_set, host, case["variables"])["compiled"]
input_value = case["steps"][2]["args"]


def value(depth=0):
    if depth > 2 or rng.randrange(3) == 0:
        return rng.choice([None, True, False, rng.randrange(1000), rng.random(), "", "x"])
    if rng.randrange(2):
        return [value(depth + 1) for _ in range(rng.randrange(4))]
    return {f"k{index}": value(depth + 1) for index in range(rng.randrange(4))}


def mutate(target):
    if rng.randrange(3) == 0:
        return value()
    if isinstance(target, dict) and target:
        key = rng.choice(list(target))
        target[key] = mutate(target[key])
    elif isinstance(target, list) and target:
        index = rng.randrange(len(target))
        target[index] = mutate(target[index])
    else:
        return value()
    return target


for _ in range(150):
    h = json.loads(json.dumps(host))
    d = json.loads(json.dumps(definition))
    s = json.loads(json.dumps(decision_set))
    c = json.loads(json.dumps(compiled))
    i = json.loads(json.dumps(input_value))
    st = json.loads(json.dumps(strategy))
    for target in [h, d, s, c, i, st]:
        if rng.randrange(2):
            mutate(target)
    calls = [
        lambda: engine.validate_host(h),
        lambda: engine.validate_variable(d, h, case["variables"]),
        lambda: engine.variable_dependencies(d, h, case["variables"]),
        lambda: engine.strategy_dependencies(st, h, case["variables"]),
        lambda: engine.variable_json_schema(h),
        lambda: engine.build_catalog(h, case["variables"], "publish", []),
        lambda: engine.validate_decision_set(s, h, case["variables"]),
        lambda: engine.compile(s, h, case["variables"]),
        lambda: engine.plan(c, "publish", "evt", {}),
        lambda: engine.decide(c, i),
        lambda: engine.resume(c, {}, []),
        lambda: engine.run_variable_tests(d, h, case["variables"]),
        lambda: engine.default_max_lag(d),
        lambda: engine.definition_hash(d),
        lambda: engine.trend_from_series("mom", [], {}, 0),
        lambda: engine.trend_from_periods(0, 0, {}, 0),
    ]
    for call in calls:
        try:
            call()
        except Exception:
            pass
print("Python randomized public-API smoke passed (150 rounds)")
