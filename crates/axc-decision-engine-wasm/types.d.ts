export type JsonValue = null | boolean | number | string | JsonValue[] | { [key: string]: JsonValue };
export type JsonObject = { [key: string]: JsonValue };
export type Issue = { code: string; path: Array<string | number>; params: JsonObject };
export type EngineInputError = { kind: "engineInput"; code: "hostInvalid" | "definitionsInvalid" | "setInvalid" | "unknownEvent" | "snapshotShape" | "stateMismatch" | "replyMismatch" | "compiledMismatch"; detail: string };
export type TimeUnit = "second" | "minute" | "hour" | "day" | "week" | "month" | "quarter" | "year";
export type NaturalUnit = "hour" | "day" | "week" | "month" | "quarter" | "year";
export type Duration = { count: number; unit: TimeUnit };
export type OutputType = "string" | "number" | "boolean" | "date" | "datetime" | "array";
export type DataType = OutputType | "enum";
export type TrendAlgorithm = "mom" | "yoy" | "half" | "slope" | "streak";
export type TrendCategory = "up" | "down" | "flat" | "insufficient";
export type TrendResult = { value: number | null; category: TrendCategory; detail: JsonObject };
export type ScriptOutcome = { status: "ok"; value: JsonValue; elapsedMs: number } | { status: "error"; error: string; elapsedMs: number } | { status: "timeout"; elapsedMs: number };
export type ScriptRuntime = (code: string, input: JsonObject, timeoutMs: number) => ScriptOutcome;
export type TestResult = { index: number; pass: boolean; value?: JsonValue; reason?: "missingInput" | "runtimeError" | "typeMismatch" | "timeout" | "mismatch" | "noScriptRuntime"; detail?: string };
export type Condition = JsonObject;
export type Outputs = { labels: string[]; decision: string | null; interrupt: boolean };
export type Branch = { condition: Condition; outputs: Outputs };
export type Frequency = { key: string; window: { count: number; unit: "minute" | "hour" | "day" } };
export type Strategy = {
  code: string; name: string; description: string; event: string;
  status: "draft" | "trial" | "online" | "offline"; priority: number; mode: "normal" | "branches";
  condition: Condition | null; plugin: JsonObject | null; outputs: Outputs | null;
  branches: Branch[] | null; else: { outputs: Outputs } | null;
  frequency: Frequency | null; pluginCall: "lazy" | "eager" | null;
};
export type DecisionSet = { version: 1; strategies: Strategy[] };
export type VariableSpec = {
  version: 1; code: string; name: string; description: string;
  kind: "aggregate" | "trend" | "lookup" | "expression" | "script"; spec: JsonObject;
};
export type AggregateSpec = {
  events: string[]; precondition: Condition | null; groupBy: string[]; function: "count" | "sum" | "distinct" | "last" | "top_n" | "max" | "min" | "avg";
  target?: string; topN?: number;
  window: { type: "near"; count: number; unit: TimeUnit } | { type: "current" | "previous"; count: 1; unit: NaturalUnit } | { type: "unbounded" };
  maxLag: Duration | null;
};
export type TrendSpec = {
  scope: { events: string[]; precondition: Condition | null; groupBy: string[]; function: "count" | "sum" | "distinct"; target?: string };
  algorithm: TrendAlgorithm; period?: Duration; offset?: Duration; range?: Duration; interval?: Duration;
  thresholds: { up: number; down: number }; minTotal: number; maxLag: Duration | null;
};
export type LookupSpec = { provider: string; config: JsonObject; key: string; onMissing: { mode: "fail" } | { mode: "default"; value: JsonValue } };
export type ExpressionSpec = { event: string | null; expression: string; outputType: OutputType; onError: { mode: "fail" } | { mode: "default"; value: JsonValue }; tests: Array<{ inputs: JsonObject; expected: JsonValue }> };
export type ScriptSpec = { inputs: Array<{ name: string; ref: string }>; code: string; outputType: OutputType; onError: { mode: "fail" } | { mode: "default"; value: JsonValue }; timeoutMs: number; tests: Array<{ inputs: JsonObject; expected: JsonValue }> };
export type PluginRequest = { requestId: string; strategy: string; plugin: string; config: JsonObject; input: JsonObject };
export type PluginReply = { requestId: string; status: "ok"; result: JsonValue } | { requestId: string; status: "failed"; error: JsonValue };
export type DecideInput = {
  eventCode: string; eventId: string; eventRecord: JsonObject;
  snapshot: { fields: JsonObject; variables: JsonObject };
  frequencyExecuted: Array<{ strategy: string; status: "trial" | "online" }>;
  decidedAt: string; pluginMode?: "asConfigured" | "allLazy" | "allEager"; scriptBudgetMs?: number;
};
export type ReportPath = Array<string | number>;
export type ReportSkipReason = "earlierBranchMatched" | "upstreamFailed" | "notSelected" | "preconditionFailed" | "awaitingPlugin" | "andShortCircuit" | "orShortCircuit";
export type ReportState = { status: "matched" | "notMatched" } | { status: "skipped"; reason: ReportSkipReason };
export type ReportNode = {
  kind: "group"; path: ReportPath; combinator: "and" | "or"; negated: boolean;
  children: ReportNode[]; rawMatched?: boolean; shortCircuitAt?: number;
} & ReportState | {
  kind: "rule"; path: ReportPath; field: string; label: string; dataType: DataType | "typedArray" | "object";
  operator: string; valueSource: "value" | "field"; value: JsonValue;
  operands?: { actual: JsonValue; expected?: JsonValue };
} & ReportState;
export type ConditionReport = {
  schemaVersion: 1; matched?: boolean; trace: ReportNode;
  decisiveRules: Array<{ path: ReportPath; matched: boolean }>;
};
export type PluginReport = {
  schemaVersion: 1;
  status: "skipped" | "needPlugin" | "decided";
  requestId?: string; input?: JsonObject; matched?: boolean; outputs?: JsonObject;
  pre: ConditionReport | null; post: ConditionReport | null;
};
export type StrategyTrace =
  | { type: "condition"; report: ConditionReport }
  | { type: "branches"; reports: ConditionReport[] }
  | { type: "plugin"; pre: ConditionReport | null; post: ConditionReport | null };
export type StrategyRecord = {
  code: string; status: "trial" | "online"; priority: number;
  conclusion: "hit" | "trialHit" | "miss" | "error" | "skipped";
  reason: null | { code: string; detail?: JsonValue }; branch: null | number | "else";
  outputs: Outputs | null; trace: StrategyTrace | null;
  plugin: null | { requestId: string | null; called: boolean; used: boolean; degraded: null | "dependsOnEarlierHits" };
};
export type VariableRecord = { code: string; kind: string; state: "ok" | "null" | "defaulted" | "failed" | "notNeeded"; reason: string | null; value: JsonValue; watermark: string | null; merged: boolean | null };
export type DecisionResult = {
  protocolVersion: 1; setVersion: string; eventCode: string; eventId: string; decidedAt: string;
  hit: boolean; decision: string | null; labels: string[]; incomplete: boolean;
  strategies: StrategyRecord[]; variables: VariableRecord[];
  frequencyMarks: Array<{ strategy: string; status: "trial" | "online"; key: { field: string; value: JsonValue }; window: Frequency["window"] }>;
};
export type Step = { status: "done"; result: DecisionResult } | { status: "paused"; requests: PluginRequest[]; state: JsonObject };
export type PlanOutput = {
  setVersion: string; eventCode: string; eventId: string; fields: string[];
  variables: JsonObject[]; frequency: Array<{ strategy: string; status: "trial" | "online"; key: { field: string; value: JsonValue }; window: Frequency["window"] }>;
};
export type Dependencies = { events: string[]; fields: string[]; variables: string[] };
export type StrategyDependencies = { fields: string[]; variables: string[] };

export const PROTOCOL_VERSION: 1;
export const PROTOCOL_CONSTANTS: JsonObject;
export function validateHost(host: JsonValue): Issue[];
export function validateVariable(def: JsonValue, host: JsonValue, variables: JsonValue[]): Issue[];
export function variableDependencies(def: JsonValue, host: JsonValue, variables: JsonValue[]): Dependencies;
export function strategyDependencies(strategy: JsonValue, host: JsonValue, variables: JsonValue[]): StrategyDependencies;
export function definitionHash(def: JsonValue): string;
export function variableJsonSchema(host: JsonValue): JsonObject;
export function buildCatalog(host: JsonValue, variables: JsonValue[], eventCode: string, earlierStrategies: string[]): JsonObject;
export function defaultMaxLag(def: JsonValue): Duration | null;
export function trendFromSeries(algorithm: TrendAlgorithm, points: number[], thresholds: { up: number; down: number }, minTotal: number): TrendResult;
export function trendFromPeriods(current: number, previous: number, thresholds: { up: number; down: number }, minTotal: number): TrendResult;
export function runVariableTests(def: JsonValue, host: JsonValue, variables: JsonValue[], scriptRuntime?: ScriptRuntime): TestResult[];
export function validateDecisionSet(set: JsonValue, host: JsonValue, variables: JsonValue[]): Issue[];
export function compile(set: JsonValue, host: JsonValue, variables: JsonValue[]): { status: "ok"; compiled: JsonObject } | { status: "invalid"; issues: Issue[] };
export function plan(compiled: JsonObject, eventCode: string, eventId: string, eventRecord: JsonObject): PlanOutput;
export function decide(compiled: JsonObject, input: DecideInput, scriptRuntime?: ScriptRuntime): Step;
export function resume(compiled: JsonObject, state: JsonObject, replies: PluginReply[], scriptRuntime?: ScriptRuntime): Step;
