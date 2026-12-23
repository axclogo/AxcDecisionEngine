//! Optional QuickJS reference implementation of the host script runtime.
//!
//! Each invocation gets a fresh engine: no modules, filesystem, network, or
//! cross-request state are exposed. The interrupt handler enforces a best-effort
//! local timeout for JavaScript bytecode; hosts embedding the core remain
//! responsible for hard process-level isolation when executing untrusted code.
#![cfg(feature = "quickjs")]

use crate::{ScriptOutcome, ScriptRuntime};
use rquickjs::{Context, Ctx, Function, Runtime};
use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

/// Reference QuickJS runtime. A new QuickJS realm is created for every `run`.
#[derive(Clone, Debug)]
pub struct QuickJsScriptRuntime {
    /// Maximum QuickJS allocation per invocation (zero means unlimited).
    pub memory_limit_bytes: usize,
    /// Maximum QuickJS stack size per invocation.
    pub stack_size_bytes: usize,
}

impl Default for QuickJsScriptRuntime {
    fn default() -> Self {
        Self {
            memory_limit_bytes: 16 * 1024 * 1024,
            stack_size_bytes: 256 * 1024,
        }
    }
}

impl QuickJsScriptRuntime {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_memory_limit(mut self, memory_limit_bytes: usize) -> Self {
        self.memory_limit_bytes = memory_limit_bytes;
        self
    }

    pub fn with_stack_size(mut self, stack_size_bytes: usize) -> Self {
        self.stack_size_bytes = stack_size_bytes;
        self
    }

    fn sandbox(ctx: Ctx<'_>) -> rquickjs::Result<()> {
        // Save the JSON parser before user code can modify global bindings.
        ctx.eval::<(), _>(
            r#"
            (function () {
                const deny = function () { throw new Error('engine sandbox: clock, randomness and I/O are unavailable'); };
                const block = function (name) {
                    try {
                        Object.defineProperty(globalThis, name, { value: deny, writable: false, configurable: false });
                    } catch (_) {}
                };
                const NativeDate = Date;
                const Clock = function () { throw new Error('engine sandbox: clock is unavailable'); };
                Clock.now = Clock.UTC = Clock.parse = deny;
                try { Object.defineProperty(globalThis, 'Date', { value: Clock, writable: false, configurable: false }); } catch (_) {}
                Math.random = deny;
                ['require', 'process', 'Deno', 'Bun', 'load', 'read', 'write', 'readbuffer', 'writebuffer',
                 'os', 'std', 'setTimeout', 'setInterval', 'fetch', 'XMLHttpRequest', 'WebSocket',
                 'console', 'print', 'scriptArgs', 'Worker'].forEach(block);
                void NativeDate;
            })();
            "#,
        )?;
        Ok(())
    }

    fn run_inner(
        &self,
        code: &str,
        input: &Value,
        timeout_ms: u64,
    ) -> Result<ScriptOutcome, String> {
        let started = Instant::now();
        let runtime = Runtime::new().map_err(|e| format!("QuickJS initialization failed: {e}"))?;
        if self.memory_limit_bytes != 0 {
            runtime.set_memory_limit(self.memory_limit_bytes);
        }
        runtime.set_max_stack_size(self.stack_size_bytes);
        let timed_out = Arc::new(AtomicBool::new(false));
        let timeout_flag = timed_out.clone();
        let deadline = Instant::now() + std::time::Duration::from_millis(timeout_ms);
        runtime.set_interrupt_handler(Some(Box::new(move || {
            if Instant::now() >= deadline {
                timeout_flag.store(true, Ordering::Relaxed);
                true
            } else {
                false
            }
        })));
        let context =
            Context::full(&runtime).map_err(|e| format!("QuickJS context creation failed: {e}"))?;
        let elapsed_ms = || started.elapsed().as_secs_f64().ceil().min(u64::MAX as f64) as u64;
        let outcome = context.with(|ctx| -> Result<Value, String> {
            Self::sandbox(ctx.clone()).map_err(|e| e.to_string())?;
            let input_js = ctx
                .json_parse(input.to_string())
                .map_err(|e| format!("invalid script input JSON: {e}"))?;
            ctx.globals()
                .set("__engineInput", input_js)
                .map_err(|e| e.to_string())?;
            ctx.eval::<(), _>(code.as_bytes().to_vec())
                .map_err(|e| format!("script compilation/execution error: {e}"))?;
            let run: Function = ctx.globals().get("run")
                .map_err(|e| format!("script must define function run(input): {e}"))?;
            let args = [ctx.globals().get::<_, rquickjs::Value>("__engineInput")
                .map_err(|e| e.to_string())?];
            let result = run.call::<_, rquickjs::Value>((args[0].clone(),))
                .map_err(|e| format!("script runtime error: {e}"))?;
            if result.is_promise() {
                return Err("asynchronous script results are not supported".into());
            }
            // Reject non-JSON values rather than silently stringifying NaN to
            // null or dropping undefined object properties.
            let replacer: Function = ctx.eval(
                "(function(key, value) { \
                    if (typeof value === 'number' && !Number.isFinite(value)) throw new Error('non-finite script result'); \
                    if (typeof value === 'undefined' || typeof value === 'function' || typeof value === 'symbol' || typeof value === 'bigint') throw new Error('non-JSON script result'); \
                    return value; \
                })"
            ).map_err(|e| e.to_string())?;
            let serialized = ctx
                .json_stringify_replacer(&result, replacer)
                .map_err(|e| format!("script result is not JSON serializable: {e}"))?
                .ok_or("script returned undefined instead of a JSON value")?;
            let serialized = serialized.to_string().map_err(|e| e.to_string())?;
            serde_json::from_str(&serialized)
                .map_err(|e| format!("script result is invalid JSON: {e}"))
        });
        if timed_out.load(Ordering::Relaxed) {
            return Ok(ScriptOutcome::Timeout {
                elapsed_ms: elapsed_ms(),
            });
        }
        match outcome {
            Ok(value) => Ok(ScriptOutcome::Ok {
                value,
                elapsed_ms: elapsed_ms(),
            }),
            Err(error) => Ok(ScriptOutcome::Error {
                error,
                elapsed_ms: elapsed_ms(),
            }),
        }
    }
}

impl ScriptRuntime for QuickJsScriptRuntime {
    fn run(&self, code: &str, input: &Value, timeout_ms: u64) -> Result<ScriptOutcome, String> {
        self.run_inner(code, input, timeout_ms)
    }
}

/// Alias for hosts that prefer the explicit reference-runtime name.
pub type QuickJsRuntime = QuickJsScriptRuntime;

#[cfg(test)]
mod limit_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn quickjs_memory_limit_returns_a_script_error() {
        let runtime = QuickJsScriptRuntime::default().with_memory_limit(1024);
        assert!(
            runtime
                .run(
                    "function run(input) { return 'x'.repeat(1000000); }",
                    &json!({}),
                    100
                )
                .is_err()
        );
    }
}
#[cfg(test)]
mod tests;
