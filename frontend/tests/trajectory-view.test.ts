import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { type TraceViewSpan } from "@/components/traces/trace-view/store/base";
import { buildTrajectoryRows, type TrajectoryRow } from "@/components/traces/trace-view/trajectory/build-rows";
import { buildStepRows, previewRequestsOf, type ViewRow } from "@/components/traces/trace-view/trajectory/build-steps";
import {
  linkToolCalls,
  parseTrajectorySteps,
  type TrajectoryLlmSpan,
  type TrajectoryToolSpan,
} from "@/lib/traces/trajectory";
import {
  buildTrajectoryItems,
  type TrajectoryItem,
  type TrajectoryMessageRow,
  withPreviews,
} from "@/lib/traces/trajectory-view";

/** Messages in trajectory order; each gets the next position on its span's side, as if the span saw only these. */
const conversation = (messages: [spanId: string, isOutput: boolean, role: string, message: unknown][]) => {
  const positions = new Map<string, number>();
  return messages.map(([spanId, isOutput, role, message], messageIndex): TrajectoryMessageRow => {
    const side = `${spanId}:${isOutput}`;
    const position = positions.get(side) ?? 0;
    positions.set(side, position + 1);
    return {
      messageIndex,
      spanId,
      isOutput,
      position,
      role,
      message: typeof message === "string" ? message : JSON.stringify(message),
    };
  });
};

/** What the route does: outputs become steps linked to the TOOL spans, then every message becomes items. */
const itemsOf = (rows: TrajectoryMessageRow[], toolSpans: TrajectoryToolSpan[] = []) => {
  const llmSpans: TrajectoryLlmSpan[] = [...new Set(rows.map((r) => r.spanId))].map((spanId, i) => ({
    spanId,
    name: "llm",
    startTime: i * 10,
  }));
  const outputs = rows.flatMap((r) =>
    r.isOutput && r.message !== "" ? [{ spanId: r.spanId, position: r.position, message: r.message }] : []
  );
  return buildTrajectoryItems(rows, linkToolCalls(parseTrajectorySteps(outputs), llmSpans, toolSpans));
};

const describeItem = (item: TrajectoryItem) => {
  switch (item.kind) {
    case "user":
      return `user@${item.spanId}: ${item.text}`;
    case "llm":
      return `${item.isOutput ? "llm" : "history"}@${item.spanId}: ${item.text ?? `(${item.reasoning ?? ""})`}`;
    case "tool":
      return `tool@${item.llmSpanId} ${item.name}${item.input ? `(${item.input})` : ""}${item.spanId ? `->${item.spanId}` : ""}`;
  }
};

describe("buildTrajectoryItems", () => {
  it("lays out an Anthropic agent loop: task, outputs, and each call", () => {
    const rows = conversation([
      ["a", false, "user", { role: "user", content: "Find cats" }],
      [
        "a",
        true,
        "assistant",
        {
          role: "assistant",
          content: [
            { type: "text", text: "Searching" },
            { type: "tool_use", id: "t1", name: "search", input: { query: "cats" } },
          ],
        },
      ],
      [
        "b",
        false,
        "tool",
        { role: "user", content: [{ type: "tool_result", tool_use_id: "t1", content: "\u001b[32m3 cats\u001b[39m" }] },
      ],
      ["b", true, "assistant", { role: "assistant", content: [{ type: "text", text: "Found 3 cats" }] }],
    ]);

    assert.deepStrictEqual(itemsOf(rows, [{ spanId: "s1", name: "search", startTime: 5 }]).map(describeItem), [
      "user@a: Find cats",
      "llm@a: Searching",
      "tool@a search->s1",
      "llm@b: Found 3 cats",
    ]);
  });

  it("reads an OpenAI Responses output stored as the whole response object (OpenAI Agents SDK)", () => {
    const response = (output: unknown[]) => ({ id: "resp_1", object: "response", model: "gpt-4o-mini", output });
    const rows = conversation([
      ["a", false, "user", { role: "user", content: "Analyse NVDA" }],
      [
        "a",
        true,
        "assistant",
        response([
          { type: "function_call", call_id: "c1", name: "web_search", arguments: '{"query":"NVDA financials"}' },
          { type: "function_call", call_id: "c2", name: "stock_lookup", arguments: '{"ticker":"NVDA"}' },
        ]),
      ],
      [
        "b",
        true,
        "assistant",
        response([{ type: "message", role: "assistant", content: [{ type: "output_text", text: "Buy" }] }]),
      ],
    ]);

    const toolSpans = [
      { spanId: "s1", name: "web_search", startTime: 5 },
      { spanId: "s2", name: "stock_lookup", startTime: 6 },
    ];
    assert.deepStrictEqual(itemsOf(rows, toolSpans).map(describeItem), [
      "user@a: Analyse NVDA",
      "llm@a: ()",
      "tool@a web_search->s1",
      "tool@a stock_lookup->s2",
      "llm@b: Buy",
    ]);
  });

  it("skips tool results, whatever role they were stored under, and keeps a mixed message's text", () => {
    const call = (id: string, name: string, args: string) => ({
      id,
      type: "function",
      function: { name, arguments: args },
    });
    const rows = conversation([
      ["a", false, "user", { role: "user", content: "Weather in Paris and Rome?" }],
      [
        "a",
        true,
        "assistant",
        {
          index: 0,
          message: {
            role: "assistant",
            content: null,
            tool_calls: [call("c1", "weather", '{"city":"Paris"}'), call("c2", "weather", '{"city":"Rome"}')],
          },
          finish_reason: "tool_calls",
        },
      ],
      ["b", false, "tool", { role: "tool", tool_call_id: "c1", content: "rainy" }],
      // Spans stored before message roles: the view takes the role from the JSON.
      ["c", false, "user", { role: "user", content: [{ type: "tool_result", tool_use_id: "c2", content: "sunny" }] }],
      [
        "c",
        false,
        "user",
        {
          role: "user",
          content: [
            { type: "tool_result", tool_use_id: "c2", content: "x" },
            { type: "text", text: "Also Oslo" },
          ],
        },
      ],
      ["d", false, "user", { role: "user", parts: [{ functionResponse: { name: "weather", response: { ok: 1 } } }] }],
    ]);

    assert.deepStrictEqual(itemsOf(rows).map(describeItem), [
      "user@a: Weather in Paris and Rome?",
      "llm@a: ()",
      "tool@a weather",
      "tool@a weather",
      "user@c: Also Oslo",
    ]);
  });

  it("shows an assistant turn the call was sent (a prefill), and skips content that is not stored", () => {
    const rows = conversation([
      ["a", false, "user", { role: "user", content: "List three colors as JSON" }],
      ["a", false, "user", "null"],
      ["a", false, "assistant", { role: "assistant", content: "[" }],
      ["a", true, "assistant", { role: "assistant", content: '"red", "green", "blue"]' }],
    ]);

    const items = itemsOf(rows);
    assert.deepStrictEqual(items.map(describeItem), [
      "user@a: List three colors as JSON",
      "history@a: [",
      'llm@a: "red", "green", "blue"]',
    ]);
    // Positions count every input message of the span, including ones no longer stored.
    assert.deepStrictEqual(
      items.map((item) => (item.kind === "tool" ? undefined : item.position)),
      [0, 2, undefined]
    );
  });
});

describe("withPreviews", () => {
  it("fills loaded text by item key, settles calls that came back empty, and keeps other items as they are", () => {
    const items: TrajectoryItem[] = [
      { kind: "user", key: "u", spanId: "a", text: "Find cats" },
      { kind: "llm", key: "a", spanId: "a", text: "raw output", reasoning: null, isOutput: true },
      { kind: "tool", key: "s1", llmSpanId: "a", spanId: "s1", name: "search", index: 0 },
      { kind: "tool", key: "a#1", llmSpanId: "a", name: "ls", index: 1 },
      { kind: "tool", key: "a#2", llmSpanId: "a", name: "open", index: 2 },
      { kind: "llm", key: "h", spanId: "b", text: "earlier turn", reasoning: null, isOutput: false },
    ];
    const shown = withPreviews(items, { a: "rendered output", s1: "cats", "a#1": "", h: "not an output" });
    assert.deepStrictEqual(
      shown.map((item) => (item.kind === "tool" ? item.input : item.text)),
      ["Find cats", "rendered output", "cats", "", undefined, "earlier turn"]
    );
    assert.equal(shown[0], items[0]);
    assert.equal(shown[4], items[4]);
    assert.equal(shown[5], items[5]);
  });
});

describe("previewRequestsOf", () => {
  it("asks for on-screen outputs' text and calls still without arguments, by LLM span, with the spans' names", () => {
    const tool = (item: Extract<TrajectoryItem, { kind: "tool" }>) => ({ type: "tool" as const, key: item.key, item });
    const rows: ViewRow[] = [
      {
        type: "step",
        key: "a",
        users: [],
        llm: {
          type: "llm",
          key: "a",
          item: { kind: "llm", key: "a", spanId: "a", text: "hi", reasoning: null, isOutput: true },
        },
        tools: [
          tool({ kind: "tool", key: "s1", llmSpanId: "a", spanId: "s1", name: "search", index: 0 }),
          tool({ kind: "tool", key: "a#1", llmSpanId: "a", name: "ls", index: 1, input: "done" }),
        ],
      },
      {
        type: "step",
        key: "h",
        users: [],
        llm: {
          type: "llm",
          key: "h",
          item: { kind: "llm", key: "h", spanId: "b", text: "earlier", reasoning: null, isOutput: false },
        },
        tools: [tool({ kind: "tool", key: "h#0", llmSpanId: "b", name: "x", input: "y" })],
      },
    ];
    const names: Record<string, string> = { a: "anthropic.messages", s1: "web_search" };
    assert.deepStrictEqual(
      previewRequestsOf(rows, (id) => names[id]),
      [{ spanId: "a", name: "anthropic.messages", text: true, calls: [{ key: "s1", index: 0, name: "web_search" }] }]
    );
  });
});

const T0 = Date.parse("2025-01-01T00:00:00.000Z");

const spansOf = (inputs: { id: string; parentId?: string; type: "LLM" | "TOOL" | "DEFAULT" }[]): TraceViewSpan[] =>
  inputs.map((input, i) => ({
    spanId: input.id,
    parentSpanId: input.parentId,
    traceId: "trace-1",
    name: input.id,
    startTime: new Date(T0 + i * 1000).toISOString(),
    endTime: new Date(T0 + (i + 1) * 1000).toISOString(),
    attributes: {},
    spanType: input.type as TraceViewSpan["spanType"],
    collapsed: false,
    inputTokens: 1,
    outputTokens: 1,
    totalTokens: 2,
    inputCost: 0,
    outputCost: 0,
    totalCost: 0,
  }));

const describeRow = (row: TrajectoryRow) => {
  const indent = row.type !== "group" && row.groupId ? "  " : "";
  switch (row.type) {
    case "group":
      return `group ${row.group.name} in=${row.input} out=${row.output ?? (row.outputCall && `call ${row.outputCall.name}`)}`;
    case "tool":
      return `${indent}tool ${row.item.name}${row.span ? ` (${row.span.spanId})` : ""}`;
    default:
      return `${indent}${row.type} ${row.item.spanId}`;
  }
};

describe("buildTrajectoryRows", () => {
  // main_1 calls Agent; the subagent (sub_1, sub_2) runs inside the Agent TOOL span; main_2 answers.
  const spans = spansOf([
    { id: "root", type: "DEFAULT" },
    { id: "main_1", parentId: "root", type: "LLM" },
    { id: "agent", parentId: "root", type: "TOOL" },
    { id: "sub_1", parentId: "agent", type: "LLM" },
    { id: "sub_read", parentId: "agent", type: "TOOL" },
    { id: "sub_2", parentId: "agent", type: "LLM" },
    { id: "main_2", parentId: "root", type: "LLM" },
  ]);
  const items: TrajectoryItem[] = [
    { kind: "user", key: "u", spanId: "main_1", text: "Explore the repo" },
    { kind: "llm", key: "main_1", spanId: "main_1", text: null, reasoning: null, isOutput: true },
    {
      kind: "tool",
      key: "agent",
      llmSpanId: "main_1",
      spanId: "agent",
      name: "Agent",
      input: "explore",
    },
    { kind: "user", key: "su", spanId: "sub_1", text: "explore" },
    { kind: "llm", key: "sub_1", spanId: "sub_1", text: null, reasoning: null, isOutput: true },
    { kind: "tool", key: "read", llmSpanId: "sub_1", spanId: "sub_read", name: "Read", input: "a.ts" },
    { kind: "llm", key: "sub_2", spanId: "sub_2", text: "done", reasoning: null, isOutput: true },
    { kind: "llm", key: "main_2", spanId: "main_2", text: "All done", reasoning: null, isOutput: true },
  ];

  it("folds a subagent's rows into a card after the call that spawned it", () => {
    assert.deepStrictEqual(buildTrajectoryRows(items, spans, new Set(), new Set()).map(describeRow), [
      "user main_1",
      "llm main_1",
      "tool Agent (agent)",
      "group agent in=explore out=done",
      "llm main_2",
    ]);
  });

  it("lists an expanded subagent's rows under its card", () => {
    const rows = buildTrajectoryRows(items, spans, new Set(), new Set(["group-agent"]));
    assert.deepStrictEqual(rows.map(describeRow), [
      "user main_1",
      "llm main_1",
      "tool Agent (agent)",
      "group agent in=explore out=done",
      "  user sub_1",
      "  llm sub_1",
      "  tool Read (sub_read)",
      "  llm sub_2",
      "llm main_2",
    ]);
    assert.deepStrictEqual(
      rows.flatMap((row) => (row.type !== "group" && row.isLast ? [row.key] : [])),
      ["sub_2"]
    );
  });

  it("places the card after the spawning call even when the subagent's first message sorts before it", () => {
    const [user, llm, agent, ...rest] = items;
    const reordered = [user, rest[0], llm, agent, ...rest.slice(1)];
    assert.deepStrictEqual(buildTrajectoryRows(reordered, spans, new Set(), new Set()).map(describeRow), [
      "user main_1",
      "llm main_1",
      "tool Agent (agent)",
      "group agent in=explore out=done",
      "llm main_2",
    ]);
  });

  it("takes the result from the last call when the subagent's last LLM call wrote no text", () => {
    const handback: TrajectoryItem[] = [
      ...items.slice(0, 6),
      { kind: "llm", key: "sub_2", spanId: "sub_2", text: null, reasoning: null, isOutput: true },
      { kind: "tool", key: "sub_2#0", llmSpanId: "sub_2", name: "SubagentHandback", index: 0 },
      items[7],
    ];
    const rows = buildTrajectoryRows(handback, spans, new Set(), new Set());
    assert.ok(rows.map(describeRow).includes("group agent in=explore out=call SubagentHandback"));
  });

  it("moves the spawning call onto the subagent's row and asks for its and the result call's arguments", () => {
    const pending = items.map((item) =>
      item.kind === "tool" && item.key === "agent" ? { ...item, input: undefined, index: 0 } : item
    );
    const withHandback: TrajectoryItem[] = [
      ...pending.slice(0, 6),
      { kind: "llm", key: "sub_2", spanId: "sub_2", text: null, reasoning: null, isOutput: true },
      { kind: "tool", key: "sub_2#0", llmSpanId: "sub_2", name: "SubagentHandback", index: 0 },
      pending[7],
    ];
    const steps = buildStepRows(buildTrajectoryRows(withHandback, spans, new Set(), new Set()));
    const step = steps[0];
    const group = steps[1];
    assert.ok(step.type === "step" && step.tools.length === 0);
    assert.ok(group.type === "group" && group.call?.item.key === "agent");
    assert.deepStrictEqual(
      previewRequestsOf([group], () => undefined).map((r) => [r.spanId, r.calls.map((c) => c.key)]),
      [
        ["main_1", ["agent"]],
        ["sub_2", ["sub_2#0"]],
      ]
    );
  });

  it("drops the spawning step when the call was all a search left of it", () => {
    const searched = spans.filter((s) => s.spanId !== "main_1");
    const steps = buildStepRows(buildTrajectoryRows(items, searched, new Set(), new Set()));
    assert.deepStrictEqual(
      steps.map((row) => row.type),
      ["group", "step"]
    );
  });

  it("keeps only rows whose spans are in the store and the timeline selection", () => {
    const searched = spans.filter((s) => s.spanId !== "main_1");
    assert.deepStrictEqual(buildTrajectoryRows(items, searched, new Set(), new Set()).map(describeRow), [
      "tool Agent (agent)",
      "group agent in=explore out=done",
      "llm main_2",
    ]);
    assert.deepStrictEqual(buildTrajectoryRows(items, spans, new Set(["main_2"]), new Set()).map(describeRow), [
      "llm main_2",
    ]);
  });
});
