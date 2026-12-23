# AxcDecisionEngine

独立、确定性的通用决策引擎。输入事件与宿主准备好的取值快照，输出决策、标签和完整执行记录；条件、插件计划与表达式均复用同一份 Rust 核心。

## 边界

- 无网络、文件、系统时钟或随机数 I/O；所有时间由 `decidedAt` 传入。
- 无跨请求状态；频控标记由宿主存储，插件和脚本由宿主执行。
- Rust、Python、WASM 三端共用实现与 `fixtures/`。
- 条件树、插件计划使用 `axc-eval` 0.6.0；CEL 使用 `cel-interpreter`。`axc-eval` 尚未发布到 crates.io，Rust 依赖为同级目录 `../AxcEval` 的本地路径，构建前需把 AxcEval 检出到 `v0.6.0`；发布后改为版本依赖。
- 核心 crate 默认不包含脚本运行时。QuickJS 参考实现仅在显式开启 `quickjs` feature 时编译；Python wheel 和 WASM 包都不包含它。

## 版本

- npm/wheel/crate 的**包版本**当前为 `1.0.0`。
- **协议版本**当前为整数 `1`，三端分别导出 `PROTOCOL_VERSION` 与 `PROTOCOL_CONSTANTS`。
- 两套版本相互独立；包版本升级不必然改变协议版本。

## 构建与验收

需要 Rust stable（含 rustfmt、clippy、llvm-tools-preview 与 `wasm32-unknown-unknown` 目标）、`cargo-llvm-cov`、uv、Node.js 22+、`wasm-pack`，且 `cargo` 在 PATH 中。

```sh
make test       # 默认 core、无 feature core、QuickJS feature core
make clippy
make coverage   # 行覆盖不低于 98%
make python     # maturin wheel → dist/wheels，自动包含类型存根与 py.typed
make wasm       # bundler/web/node → dist/package
make smoke      # 三端 fixture、Python/WASM JCS 逐字节比较、npm 干净安装
npm install
npm run schema  # Ajv 2020-12 元模式与合法 fixture 实例校验
npm run types   # TypeScript 声明消费检查
```

`make smoke` 可重复执行；Python 虚拟环境会显式清理重建。

## Python

```python
import axc_decision_engine as engine

compiled = engine.compile(decision_set, host, variables)["compiled"]
plan = engine.plan(compiled, "publish", "evt-1", {"user": "u1"})
step = engine.decide(compiled, {
    "eventCode": "publish", "eventId": "evt-1", "eventRecord": {"user": "u1"},
    "snapshot": {"fields": {}, "variables": {}},
    "frequencyExecuted": [], "decidedAt": "2026-01-01T00:00:00Z",
})
assert step["status"] in ("done", "paused")
assert engine.PROTOCOL_VERSION == 1
```

脚本运行时是可选的同步回调 `run(code, input, timeout_ms)`，返回 `{status, value/error, elapsedMs}`。绑定在 `decide`/`resume` 期间释放 GIL，仅在回调时重新获取。`elapsedMs` 为非负数时向上取整，负数或非数字按 0。

引擎错误抛出 `engine.EngineInputError`（`ValueError` 子类），并有 `kind`、`code`、`detail` 属性；`str(error)` 是载荷 JSON 文本。类型存根维护在仓库根目录 `axc_decision_engine.pyi`，wheel 中为 `__init__.pyi` 与 `py.typed`。

## WASM

```js
import {
  PROTOCOL_VERSION, PROTOCOL_CONSTANTS, compile, decide,
} from "@axclogo/decision-engine";

const compiled = compile(set, host, variables).compiled;
const step = decide(compiled, input); // 普通 JS 对象，不是 JSON 字符串
```

也提供 `@axclogo/decision-engine/web` 与 `/node` 入口及 TypeScript 声明。三个 target 和 npm 包根入口都导出 `PROTOCOL_VERSION`、`PROTOCOL_CONSTANTS`。脚本回调为可选同步 JS 函数；WASM 不包含 QuickJS。

引擎错误抛出 `Error` 实例，带 `kind`、`code`、`detail` 属性，`message` 是载荷 JSON 文本。

## 已知 CEL 差异

`cel-interpreter` 在个别类型检查上比 CEL 标准宽松，当前保留其行为并在 README 明示：

- 类型不符的 `contains` 可能返回 `false`，例如 `item.contains(5)`。
- 数组下标越界可能不报错，例如 `tags[5]`。
- 逻辑运算和三元条件使用 truthiness；字符串 `in` 使用子串匹配。
- 部分多变量宏的绑定行为与标准不一致。

引擎不重写解释器；语法、引用和宿主函数/方法白名单由编译层检查，运算类型错误在运行时报告。

## Fixtures 与扩展字段

`fixtures/` 是跨端规范输入/期望输出。脚本桩 `scriptStubs` 属于第 9 节格式。以下字段是测试驱动扩展，不属于引擎协议：

- `dependencies.json`：`catalog`、`cycleExpect`、`expectError`、`definitionHash`、`defaultMaxLag`、`expectStrategy`。
- `decide/*.json`：`dependencyCompleteness`、`fieldStrategies`。
- `pass-through-issues.json`：AxcEval 透传问题码的直接触发样例；`requestMismatch`、`reservedField`、`negationDisabled`、`fieldRefRequired` 由 Rust 回归测试直接调用 AxcEval 验证。

`state` 只比较是否存在；其余输出按 JCS 全等比较。`scripts/compare-fixtures.mjs` 对 Python 与 WASM 的全部决策步骤做逐字节 JCS 比较。
