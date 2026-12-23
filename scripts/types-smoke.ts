import {
  PROTOCOL_VERSION,
  PROTOCOL_CONSTANTS,
  trendFromPeriods,
  plan,
  decide,
  type DecideInput,
  type JsonObject,
  type PlanOutput,
  type Step,
  type StrategyRecord,
  type ConditionReport,
  type ReportNode,
  type ReportSkipReason,
} from "../dist/package/axc_decision_engine_wasm";

const version: 1 = PROTOCOL_VERSION;
const constants: JsonObject = PROTOCOL_CONSTANTS;
const trend = trendFromPeriods(1, 2, { up: 1, down: 1 }, 0);
const input: DecideInput = {
  eventCode: "publish",
  eventId: "evt",
  eventRecord: {},
  snapshot: { fields: {}, variables: {} },
  frequencyExecuted: [],
  decidedAt: "2026-01-01T00:00:00Z",
};
declare const compiled: JsonObject;
const output: PlanOutput = plan(compiled, "publish", "evt", {});
const step: Step = decide(compiled, input);
declare const record: StrategyRecord;
if (step.status === "done") {
  for (const strategy of step.result.strategies) {
    const trace = strategy.trace;
    if (trace?.type === "condition") {
      const report: ConditionReport = trace.report;
      const root: ReportNode = report.trace;
      if (root.kind === "group" && root.status === "skipped") {
        const reason: ReportSkipReason = root.reason;
        void reason;
      }
      if (root.kind === "rule" && root.operands) {
        const actual = root.operands.actual;
        void actual;
      }
    } else if (trace?.type === "branches") {
      for (const report of trace.reports) {
        const schema: 1 = report.schemaVersion;
        void schema;
      }
    } else if (trace?.type === "plugin") {
      const pre: ConditionReport | null = trace.pre;
      const post: ConditionReport | null = trace.post;
      void [pre, post];
    }
  }
}
const conclusion: StrategyRecord["conclusion"] = record.conclusion;
void [version, constants, trend, output, step, conclusion];
