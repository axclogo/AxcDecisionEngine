#!/usr/bin/env python3
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import axc_decision_engine as api
from scripts.fixture_runtime import run_step

records = []
for file in sorted((Path(__file__).resolve().parents[1] / "fixtures" / "decide").glob("*.json")):
    case = json.loads(file.read_text())
    compiled = state = None
    for index, step in enumerate(case["steps"]):
        out, compiled, state = run_step(api, case, step, compiled, state, [])
        if isinstance(out, dict):
            out = {key: value for key, value in out.items() if key != "state"}
        records.append({"name": file.name, "step": index, "op": step["op"], "output": out})
json.dump(records, sys.stdout, ensure_ascii=False, separators=(",", ":"))
