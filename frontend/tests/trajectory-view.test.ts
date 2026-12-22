import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { type TraceViewSpan } from "@/components/traces/trace-view/store/base";
import { buildBlocks } from "@/components/traces/trace-view/trajectory/build-blocks";
import { buildTrajectoryRows, type TrajectoryRow } from "@/components/traces/trace-view/trajectory/build-rows";
import { buildStepRows, previewRequestsOf, type ViewRow } from "@/components/traces/trace-view/trajectory/build-steps";
import { findCallResult, toolOutputText } from "@/lib/traces/tool-output";
import {
  linkToolCalls,
  parseTrajectorySteps,
  type TrajectoryLlmSpan,
  type TrajectoryToolSpan,
} from "@/lib/traces/trajectory";
import { buildTrajectoryRequest } from "@/lib/traces/trajectory-request";
import {
  buildTrajectoryItems,
  type TrajectoryItem,
  type TrajectoryMessageRow,
  withPreviews,
  withRepeatedOutputs,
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

    assert.deepStrictEqual(
      itemsOf(rows, [{ spanId: "s1", name: "search", startTime: 5, input: { query: "cats" } }]).map(describeItem),
      ["user@a: Find cats", "llm@a: Searching", "tool@a search(cats)->s1", "llm@b: Found 3 cats"]
    );
  });

  it("keeps thinking next to a response, and marks what a row holds only the start of", () => {
    const output = (thinking: string, text: string) => ({
      role: "assistant",
      content: [
        { type: "thinking", thinking, signature: "sig" },
        { type: "text", text },
      ],
    });
    const rows = conversation([
      ["a", false, "user", { role: "user", content: "u".repeat(5000) }],
      ["a", true, "assistant", output("Short thought", "Short answer")],
      ["b", true, "assistant", output("t".repeat(3000), "x".repeat(3000))],
    ]);
    const items = itemsOf(rows, []).filter((item) => item.kind !== "tool");
    assert.deepStrictEqual(
      items.map((item) => [item.text?.length, item.kind === "llm" ? item.reasoning?.length : null, !!item.isPartial]),
      [
        [4001, null, true],
        ["Short answer".length, "Short thought".length, false],
        [2001, 401, true],
      ]
    );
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
      { spanId: "s1", name: "web_search", startTime: 5, input: { query: "NVDA financials" } },
      { spanId: "s2", name: "stock_lookup", startTime: 6, input: { ticker: "NVDA" } },
    ];
    assert.deepStrictEqual(itemsOf(rows, toolSpans).map(describeItem), [
      "user@a: Analyse NVDA",
      "llm@a: ()",
      "tool@a web_search(NVDA financials)->s1",
      "tool@a stock_lookup(NVDA)->s2",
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
      "tool@a weather(Paris)",
      "tool@a weather(Rome)",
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
    // Input positions count every input message of the span, including ones no longer stored; an output's is where
    // the output starts.
    assert.deepStrictEqual(
      items.map((item) => (item.kind === "tool" ? undefined : item.position)),
      [0, 2, 0]
    );
  });
});

describe("withPreviews", () => {
  it("replaces an output's text by its render, and keeps other items as they are", () => {
    const items: TrajectoryItem[] = [
      { kind: "user", key: "u", spanId: "a", text: "Find cats" },
      { kind: "llm", key: "a", spanId: "a", text: '{"n":3}', reasoning: null, isOutput: true },
      { kind: "llm", key: "h", spanId: "b", text: "earlier turn", reasoning: null, isOutput: false },
    ];
    const shown = withPreviews(items, { a: "3 cats", h: "not an output" });
    assert.deepStrictEqual(
      shown.map((item) => item.kind !== "tool" && item.text),
      ["Find cats", "3 cats", "earlier turn"]
    );
    assert.equal(shown[0], items[0]);
    assert.equal(shown[2], items[2]);
  });
});

describe("previewRequestsOf", () => {
  it("asks for structured outputs only, with their spans' names", () => {
    const step = (key: string, text: string, isOutput = true): ViewRow => ({
      type: "step",
      key,
      users: [],
      llm: { type: "llm", key, item: { kind: "llm", key, spanId: key, text, reasoning: null, isOutput } },
      tools: [],
    });
    const rows = [step("prose", "Hi"), step("json", '{"n":3}'), step("earlier", '{"n":1}', false)];
    assert.deepStrictEqual(
      previewRequestsOf(rows, (id) => `${id}-span`),
      [{ spanId: "json", name: "json-span" }]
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
      buildStepRows(rows).flatMap((row) => (row.type === "step" && row.isLast ? [row.key] : [])),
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

  it("moves the spawning call out of its step and onto the subagent's row", () => {
    const [step, group] = buildStepRows(buildTrajectoryRows(items, spans, new Set(), new Set()));
    assert.ok(step.type === "step" && step.tools.length === 0);
    assert.ok(group.type === "group" && group.call?.item.key === "agent");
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

describe("buildBlocks", () => {
  const llm = (key: string, text: string | null): TrajectoryRow => ({
    type: "llm",
    key,
    item: { kind: "llm", key, spanId: key, text, reasoning: null, isOutput: true },
    // A step counts its LLM call only when that span is loaded.
    span: { spanId: key } as Extract<TrajectoryRow, { type: "llm" }>["span"],
  });
  const tool = (key: string, llmSpanId: string): TrajectoryRow => ({
    type: "tool",
    key,
    item: { kind: "tool", key, llmSpanId, spanId: key, name: "Read", input: "a.ts" },
  });
  const group = (key: string): TrajectoryRow => ({
    type: "group",
    key,
    toolSpanId: "none",
    spanIds: new Set(),
    input: null,
    output: null,
    group: { groupId: key } as Extract<TrajectoryRow, { type: "group" }>["group"],
  });
  const child = (row: TrajectoryRow, groupId: string) => ({ ...row, groupId }) as TrajectoryRow;
  const describeBlock = (row: ViewRow) => {
    const tools = row.type === "step" ? row.tools.map((t) => t.key).join(",") : "";
    const edges = [row.block?.starts && "starts", row.block?.ends && "ends"].filter(Boolean);
    return [`${row.key}(${tools}) in ${row.block?.key}`, ...edges].join(" ");
  };

  it("starts a block at every LLM call, also at one that wrote nothing", () => {
    const rows = [llm("a", "Looking"), tool("t1", "a"), llm("b", null), tool("t2", "b"), tool("t3", "b")];
    assert.deepStrictEqual(buildBlocks(buildStepRows(rows)).map(describeBlock), [
      "a(t1) in a starts ends",
      "b(t2,t3) in b starts ends",
    ]);
  });

  it("keeps a subagent and the calls after it in the block of the LLM call that started them", () => {
    const rows = [llm("a", null), group("g"), tool("t", "a"), llm("b", null), tool("u", "b")];
    assert.deepStrictEqual(buildBlocks(buildStepRows(rows)).map(describeBlock), [
      "a() in a starts",
      "g() in a",
      "t(t) in a ends",
      "b(u) in b starts ends",
    ]);
  });

  it("splits a block around the steps of an expanded subagent, which are blocks of their own", () => {
    const rows = [
      llm("a", "Looking"),
      group("g"),
      child(llm("s1", "Reading"), "g"),
      child(tool("st", "s1"), "g"),
      tool("t", "a"),
      llm("b", null),
    ];
    assert.deepStrictEqual(buildBlocks(buildStepRows(rows)).map(describeBlock), [
      "a() in a starts",
      "g() in a",
      "s1(st) in s1 starts ends",
      "t(t) in a ends",
      "b() in b starts ends",
    ]);
  });

  it("does not put a tool call under another LLM call when a search hid its own", () => {
    const rows = [llm("a", "Looking"), tool("t1", "a"), tool("t2", "hidden")];
    assert.deepStrictEqual(buildBlocks(buildStepRows(rows)).map(describeBlock), [
      "a(t1) in a starts ends",
      "t2(t2) in t2 starts ends",
    ]);
  });
});

describe("toolOutputText", () => {
  it("reads text parts as one string and leaves long text alone", () => {
    const long = "a b ".repeat(1000);
    assert.strictEqual(toolOutputText(long), long);
    assert.strictEqual(
      toolOutputText([
        { type: "text", text: "one" },
        { type: "text", text: long },
      ]),
      `one\n${long}`
    );
    assert.strictEqual(toolOutputText(null), null);
  });

  it("shows an encoded image as its size", () => {
    const text = toolOutputText([
      { type: "text", text: "Took a screenshot" },
      { type: "image", source: { type: "base64", media_type: "image/png", data: "iVBORw0KGgo".repeat(1000) } },
    ]);
    assert.ok(text?.includes("Took a screenshot") && text.includes("<11000 base64 characters>"));
    assert.ok(text !== null && text.length < 300);
  });
});

describe("findCallResult", () => {
  const anthropic = JSON.stringify({
    role: "user",
    content: [
      { type: "tool_result", tool_use_id: "t1", content: "3 cats" },
      { type: "tool_result", tool_use_id: "t2", content: [{ type: "text", text: "2 dogs" }] },
    ],
  });
  const openai = JSON.stringify({ role: "tool", tool_call_id: "c1", content: "sunny" });

  it("finds a call's result by its id, in each provider's messages", () => {
    assert.strictEqual(findCallResult([openai, anthropic], "t2"), "2 dogs");
    assert.strictEqual(findCallResult([anthropic, openai], "c1"), "sunny");
  });

  it("is null when a message only mentions the id", () => {
    assert.strictEqual(findCallResult([JSON.stringify({ role: "user", content: "what did t1 return?" })], "t1"), null);
  });
});

describe("withRepeatedOutputs", () => {
  const row = (spanId: string, message: unknown): TrajectoryMessageRow => ({
    messageIndex: 0,
    spanId,
    isOutput: true,
    position: 0,
    role: "assistant",
    message: JSON.stringify(message),
  });
  const llm = (spanId: string, startTime: number) => ({ spanId, name: "llm", startTime });
  const answer = { role: "assistant", content: "Done." };

  it("puts a lead's answer that repeats its subagent's back where the lead gave it", () => {
    const rows = [row("lead-1", { role: "assistant", content: "Asking" }), row("sub", answer), row("lead-3", answer)];
    const spans = [llm("lead-1", 1), llm("sub", 2), llm("lead-2", 3), llm("lead-3", 4)];
    const all = withRepeatedOutputs(rows, [{ spanId: "lead-2", output: JSON.stringify([answer]) }], spans);
    assert.deepStrictEqual(
      all.map((r) => r.spanId),
      ["lead-1", "sub", "lead-2", "lead-3"]
    );
    const items = buildTrajectoryItems(all, linkToolCalls(parseTrajectorySteps(all), spans, []));
    assert.deepStrictEqual(
      items.map((item) => item.kind === "llm" && item.text),
      ["Asking", "Done.", "Done.", "Done."]
    );
  });

  it("adds nothing for a span without a stored output", () => {
    const rows = [row("a", answer)];
    for (const output of ["", "null", "[]"]) {
      assert.deepStrictEqual(withRepeatedOutputs(rows, [{ spanId: "b", output }], [llm("a", 1), llm("b", 2)]), rows);
    }
  });
});

describe("buildTrajectoryRequest", () => {
  const span = (spanId: string, spanType: string, parentSpanId?: string, attributes = {}) =>
    ({ spanId, spanType, parentSpanId, attributes, name: spanId, startTime: "2026-01-01T00:00:00Z" }) as TraceViewSpan;

  it("takes a spawning call's id from the subagent's spans, and marks LLM spans that wrap another", () => {
    const spawned = { "lmnr.spawning_subagent.span_id": "agent", "lmnr.spawning_subagent.tool_use_id": "toolu_1" };
    const { llmSpans, toolSpans } = buildTrajectoryRequest([
      span("root", "DEFAULT"),
      span("lead", "LLM", "root"),
      span("agent", "TOOL", "root"),
      span("sub", "LLM", "agent", spawned),
      span("read", "TOOL", "agent", { ...spawned, "gen_ai.tool.call.id": "toolu_2" }),
      span("chain", "LLM", "root"),
      span("provider", "LLM", "chain"),
    ]);
    assert.deepStrictEqual(
      toolSpans.map((s) => [s.spanId, s.callId]),
      [
        ["agent", "toolu_1"],
        ["read", "toolu_2"],
      ]
    );
    assert.deepStrictEqual(
      llmSpans.filter((s) => s.nested).map((s) => s.spanId),
      ["chain", "provider"]
    );
  });
});
