# Patched CEL crates

`cel-parser` 0.10.1 and `cel-interpreter` 0.10.0 are the crates.io releases
(MIT, upstream https://github.com/clarkmcc/cel-rust), wired in through
`[patch.crates-io]` in the workspace `Cargo.toml`. Each change is marked
`Patched (AxcDecisionEngine)` in the source.

## Why
On `wasm32-unknown-unknown` a Rust panic aborts: the call throws
`RuntimeError: unreachable` and the instance is not guaranteed to be usable
afterwards. Natively the engine could catch these panics, so only the WASM build
failed. The engine therefore needs CEL code that returns errors instead of
panicking on user input.

## Changes
- `cel-parser/src/gen/celparser.rs`: after a syntax error ANTLR yields the error
  alternative of the `unary`, `member`, `primary`, `escapeIdent` and `literal`
  rules. Their base contexts had no `Visitable` implementation, so visiting them
  hit antlr4rust 0.3's default `accept`, which is `unreachable!()`. Triggered by
  incomplete input such as `amount >`, `a +`, `"abc`, `'x`. They now implement
  `accept` as a no-op; the syntax error is already recorded by the parser's error
  listener, so `parse` returns the normal syntax error.
- `cel-interpreter/src/objects.rs`: three `todo!`/`panic!` arms now return an
  `ExecutionError`:
  - comprehension macros over a non-list/map value, e.g. `amount.all(x, x > 1)`;
  - message construction, e.g. `Foo{a: 1}`;
  - a struct field inside a map literal.

## Removal
Upstream `cel` 0.16 no longer has these panics (antlr4rust 0.6 makes the default
`accept` a no-op). Moving to it is an API migration of `src/cel.rs`. Once that
is done, delete `vendor/` and the `[patch.crates-io]` entries.
