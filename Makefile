.PHONY: test check fmt clippy coverage python wasm smoke
CARGO ?= cargo
test:
	$(CARGO) test --workspace --exclude axc-decision-engine-python
	$(CARGO) test -p axc-decision-engine --no-default-features
	$(CARGO) test -p axc-decision-engine --features quickjs
check:
	$(CARGO) check --workspace --all-targets
fmt:
	$(CARGO) fmt --all -- --check
clippy:
	$(CARGO) clippy --workspace --all-targets -- -D warnings
	$(CARGO) clippy -p axc-decision-engine --all-targets --features quickjs -- -D warnings
coverage:
	mkdir -p target/coverage
	CARGO_TARGET_DIR=target/coverage-repro $(CARGO) llvm-cov -p axc-decision-engine --features quickjs --lcov --output-path target/coverage/lcov.info --ignore-filename-regex "/vendor/" --fail-under-lines 98 -- --test-threads=1
python:
	uvx maturin build --release --interpreter python3.13 --out dist/wheels
wasm:
	wasm-pack build --release --target bundler --out-dir $(CURDIR)/dist/bundler --out-name axc_decision_engine_wasm crates/axc-decision-engine-wasm
	wasm-pack build --release --target web --out-dir $(CURDIR)/dist/web --out-name axc_decision_engine_wasm crates/axc-decision-engine-wasm
	wasm-pack build --release --target nodejs --out-dir $(CURDIR)/dist/node --out-name axc_decision_engine_wasm crates/axc-decision-engine-wasm
	node scripts/export-wasm-constants.mjs
	node scripts/package-wasm.mjs
smoke: python wasm
	uv venv --clear --python python3.13 .venv
	uv pip install --python .venv/bin/python --force-reinstall dist/wheels/*.whl
	.venv/bin/python -m unittest scripts.test_fixture_runtime
	.venv/bin/python scripts/smoke.py
	.venv/bin/python scripts/randomized_smoke.py
	node scripts/smoke.mjs
	node scripts/randomized_smoke.mjs
	node scripts/compare-fixtures.mjs
	cd dist/package && npm pack --silent
	node scripts/smoke-npm.mjs
