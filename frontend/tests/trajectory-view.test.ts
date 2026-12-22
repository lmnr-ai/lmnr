import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { type TraceViewSpan } from "@/components/traces/trace-view/store/base";
import { buildBlocks } from "@/components/traces/trace-view/trajectory/build-blocks";
import { buildTrajectoryRows, type TrajectoryRow } from "@/components/traces/trace-view/trajectory/build-rows";
import { buildStepRows, type ViewRow } from "@/components/traces/trace-view/trajectory/build-steps";
import { findCallResult, toolOutputText } from "@/lib/traces/tool-output";
import { linkToolCalls, parseTrajectorySteps, type TrajectoryToolSpan } from "@/lib/traces/trajectory";
import { buildTrajectoryRequest } from "@/lib/traces/trajectory-request";
import {
  buildTrajectoryItems,
  type TrajectoryItem,
  type TrajectoryMessageRow,
  withRepeatedOutputs,
} from "@/lib/traces/trajectory-view";

// Results are compared as one line of text, items and rows joined by " | ".
const text = (value: string) => ({ type: "text", text: value });
const user = (content: unknown) => ({ role: "user", content });
const assistant = (content: unknown) => ({ role: "assistant", content });
const result = (id: string, content: unknown) => ({ type: "tool_result", tool_use_id: id, content });
const llmSpan = (spanId: string, startTime: number) => ({ spanId, name: "llm", startTime });

type Message = [spanId: string, side: "in" | "out", message: unknown, role?: string];

const rowsOf = (messages: Message[]) =>
  messages.map(
    ([spanId, side, message, role = side === "in" ? "user" : "assistant"], messageIndex): TrajectoryMessageRow => ({
      messageIndex,
      spanId,
      isOutput: side === "out",
      position: messages.slice(0, messageIndex).filter((m) => m[0] === spanId && m[1] === side).length,
      role,
      message: typeof message === "string" ? message : JSON.stringify(message),
    })
  );

/** What the route does: outputs become steps linked to the TOOL spans, then every message becomes items. */
const itemsOf = (messages: Message[], toolSpans: TrajectoryToolSpan[] = []) => {
  const rows = rowsOf(messages);
  const llmSpans = [...new Set(rows.map((row) => row.spanId))].map((spanId, i) => llmSpan(spanId, i * 10));
  const outputs = rows.filter((row) => row.isOutput && row.message !== "");
  return buildTrajectoryItems(rows, linkToolCalls(parseTrajectorySteps(outputs), llmSpans, toolSpans));
};

const describeItem = (item: TrajectoryItem) => {
  if (item.kind === "tool") return `${item.name}(${item.input})${item.spanId ? `->${item.spanId}` : ""}`;
  const kind = item.kind === "user" ? "user" : item.isOutput ? "llm" : "history";
  return `${kind}@${item.spanId}#${item.position}: ${item.text?.slice(0, 25)}`;
};

describe("buildTrajectoryItems", () => {
  it("lays out the conversation without tool results, whatever role they were stored under", () => {
    const search = { type: "tool_use", id: "t1", name: "search", input: { query: "cats" } };
    const items = itemsOf(
      [
        ["a", "in", user("Find cats")],
        ["a", "out", assistant([text("Searching"), search])],
        ["b", "in", user([result("t1", "3 cats")]), "tool"],
        // Stored before message roles: the role comes from the JSON.
        ["c", "in", user([result("t1", "3 cats")])],
        ["c", "in", user([result("t1", "3 cats"), text("Also dogs")])],
        ["d", "in", { role: "user", parts: [{ functionResponse: { name: "search", response: { ok: 1 } } }] }],
        ["d", "out", assistant("Done")],
      ],
      [{ spanId: "s1", name: "any", startTime: 5, input: { query: "cats" } }]
    );
    const expected =
      "user@a#0: Find cats | llm@a#0: Searching | search(cats)->s1 | user@c#1: Also dogs | llm@d#0: Done";
    assert.equal(items.map(describeItem).join(" | "), expected);
  });

  it("marks what it holds only the start of", () => {
    const output = (length: number) =>
      assistant([{ type: "thinking", thinking: "t".repeat(length), signature: "s" }, text("x".repeat(length))]);
    const items = itemsOf([
      ["a", "in", user("u".repeat(5000))],
      ["a", "out", output(10)],
      ["b", "out", output(3000)],
    ]);
    const describeSize = (item: TrajectoryItem) =>
      item.kind === "llm"
        ? [item.text?.length, item.reasoning?.length, item.isPartial, item.isReasoningPartial]
        : item.kind === "user" && [item.text.length, item.isPartial];
    assert.deepEqual(items.map(describeSize), [
      [4001, true],
      [10, 10, undefined, undefined],
      [2001, 2001, true, true],
    ]);
  });

  it("shows a prefill and a note for messages too large to read, and skips content that is not stored", () => {
    const items = itemsOf([
      ["a", "in", user("Draw a cat")],
      ["a", "in", "null"],
      ["a", "in", ""],
      ["a", "in", assistant("["), "assistant"],
      ["a", "out", ""],
      ["b", "in", "", "tool"],
      ["b", "in", "", "assistant"],
      ["b", "out", assistant("Done")],
    ]);
    const note = "This message is too large";
    const expected = `user@a#0: Draw a cat | user@a#2: ${note} | history@a#3: [ | llm@a#0: ${note} | history@b#1: ${note} | llm@b#0: Done`;
    assert.equal(items.map(describeItem).join(" | "), expected);
  });
});

describe("withRepeatedOutputs", () => {
  const spans = [llmSpan("lead-1", 1), llmSpan("sub", 2), llmSpan("lead-2", 3), llmSpan("lead-3", 4)];
  const rows = rowsOf(["lead-1", "sub", "lead-3"].map((spanId) => [spanId, "out", assistant("Done.")]));

  it("puts a lead's answer that repeats its subagent's back where the lead gave it, when it is stored", () => {
    const spanIds = (output: string) =>
      withRepeatedOutputs(rows, [{ spanId: "lead-2", output }], spans).map((row) => row.spanId);
    assert.deepEqual(spanIds(JSON.stringify([assistant("Done.")])), ["lead-1", "sub", "lead-2", "lead-3"]);
    for (const none of ["", "null", "[]"]) assert.deepEqual(spanIds(none), ["lead-1", "sub", "lead-3"]);
  });
});

const spanOf = (spanId: string, spanType: string, parentSpanId?: string, attributes = {}) =>
  ({ spanId, spanType, parentSpanId, attributes, name: spanId, startTime: "2026-01-01T00:00:00Z" }) as TraceViewSpan;

describe("buildTrajectoryRequest", () => {
  it("takes a call's id from its span, or for a spawning one from the subagent's", () => {
    const spawned = { "lmnr.spawning_subagent.span_id": "agent", "lmnr.spawning_subagent.tool_use_id": "t1" };
    const { toolSpans } = buildTrajectoryRequest([
      spanOf("agent", "TOOL"),
      spanOf("read", "TOOL", "agent", { ...spawned, "gen_ai.tool.call.id": "t2" }),
      spanOf("bash", "TOOL", undefined, { "claude_code.tool.id": "t3" }),
    ]);
    assert.equal(toolSpans.map((s) => `${s.spanId}:${s.callId}`).join(" "), "agent:t1 read:t2 bash:t3");
  });

  it("marks LLM spans that wrap another, but not a lead and its subagent's", () => {
    const { llmSpans } = buildTrajectoryRequest([
      spanOf("chain", "LLM"),
      spanOf("provider", "LLM", "chain"),
      spanOf("lead", "LLM"),
      spanOf("agent", "TOOL", "lead"),
      spanOf("sub", "LLM", "agent"),
    ]);
    assert.equal(
      llmSpans.map((s) => `${s.spanId}:${!!s.nested}`).join(" "),
      "chain:true provider:true lead:false sub:false"
    );
  });
});

const llmItem = (key: string, value: string | null): TrajectoryItem => ({
  kind: "llm",
  key,
  spanId: key,
  text: value,
  reasoning: null,
  isOutput: true,
});
const toolItem = (key: string, llmSpanId: string, name: string): TrajectoryItem => ({
  kind: "tool",
  key,
  llmSpanId,
  spanId: key,
  name,
  input: "a.ts",
});

const describeRow = (row: TrajectoryRow) => {
  if (row.type === "group") return `[${row.group.name} in=${row.input} out=${row.output ?? row.outputCall?.name}]`;
  return `${row.groupId ? "-" : ""}${row.type === "user" ? "user" : row.key}`;
};

describe("buildTrajectoryRows", () => {
  // main_1 calls Agent; the subagent (sub_1, sub_2) runs inside the Agent TOOL span; main_2 answers.
  const spans = [
    spanOf("root", "DEFAULT"),
    spanOf("main_1", "LLM", "root"),
    spanOf("agent", "TOOL", "root"),
    spanOf("sub_1", "LLM", "agent"),
    spanOf("read", "TOOL", "agent"),
    spanOf("sub_2", "LLM", "agent"),
    spanOf("main_2", "LLM", "root"),
  ].map((span, i) => ({ ...span, startTime: `2026-01-01T00:00:0${i}Z`, endTime: `2026-01-01T00:00:0${i + 1}Z` }));
  const items: TrajectoryItem[] = [
    { kind: "user", key: "u", spanId: "main_1", text: "Explore the repo" },
    llmItem("main_1", null),
    toolItem("agent", "main_1", "Agent"),
    { kind: "user", key: "su", spanId: "sub_1", text: "explore" },
    llmItem("sub_1", null),
    toolItem("read", "sub_1", "Read"),
    llmItem("sub_2", "done"),
    llmItem("main_2", "All done"),
  ];
  const build = ({
    from = items,
    store = spans,
    visible = [],
    expanded = [],
  }: {
    from?: TrajectoryItem[];
    store?: TraceViewSpan[];
    visible?: string[];
    expanded?: string[];
  }) => buildTrajectoryRows(from, store, new Set(visible), new Set(expanded));
  const lineOf = (options: Parameters<typeof build>[0]) => build(options).map(describeRow).join(" | ");
  const folded = "user | main_1 | agent | [agent in=explore out=done] | main_2";
  const withoutMain1 = spans.filter((span) => span.spanId !== "main_1");

  it("folds a subagent into one row after the call that spawned it, and lists its rows when expanded", () => {
    assert.equal(lineOf({}), folded);
    // Also when the subagent's first message sorts before the call.
    assert.equal(lineOf({ from: [items[0], items[3], items[1], items[2], ...items.slice(4)] }), folded);
    const expanded = build({ expanded: ["group-agent"] });
    const line = "user | main_1 | agent | [agent in=explore out=done] | -user | -sub_1 | -read | -sub_2 | main_2";
    assert.equal(expanded.map(describeRow).join(" | "), line);
    const last = buildStepRows(expanded).filter((row) => row.type === "step" && row.isLast);
    assert.deepEqual(
      last.map((row) => row.key),
      ["sub_2"]
    );
  });

  it("takes a subagent's result from its last call when it ended without text", () => {
    const from = [...items.slice(0, 6), llmItem("sub_2", null), toolItem("back", "sub_2", "Handback"), items[7]];
    assert.ok(lineOf({ from }).includes("[agent in=explore out=Handback]"));
  });

  it("keeps rows whose spans are in the store and the timeline selection", () => {
    assert.equal(lineOf({ store: withoutMain1 }), "agent | [agent in=explore out=done] | main_2");
    assert.equal(lineOf({ visible: ["main_2"] }), "main_2");
  });

  it("moves the spawning call onto the subagent's row, and drops a step that leaves empty", () => {
    const [step, group] = buildStepRows(build({}));
    assert.ok(step.type === "step" && step.tools.length === 0);
    assert.ok(group.type === "group" && group.call?.item.key === "agent");
    assert.deepEqual(
      buildStepRows(build({ store: withoutMain1 })).map((row) => row.type),
      ["group", "step"]
    );
  });
});

describe("buildBlocks", () => {
  const llm = (key: string) =>
    // A step counts its LLM call only when that span is loaded.
    ({ type: "llm", key, item: llmItem(key, null), span: { spanId: key } }) as TrajectoryRow;
  const tool = (key: string, llmSpanId: string) =>
    ({ type: "tool", key, item: toolItem(key, llmSpanId, "Read") }) as TrajectoryRow;
  const group = { type: "group", key: "g", toolSpanId: "none", group: { groupId: "g" } } as TrajectoryRow;
  const child = (row: TrajectoryRow) => ({ ...row, groupId: "g" }) as TrajectoryRow;
  /** Each row as its key, its tools and its block, in brackets where the block starts and ends. */
  const describeBlock = (row: ViewRow) => {
    const tools = row.type === "step" ? row.tools.map((t) => `+${t.key}`).join("") : "";
    return `${row.block?.starts ? "[" : ""}${row.key}${tools}:${row.block?.key}${row.block?.ends ? "]" : ""}`;
  };
  const blocksOf = (...rows: TrajectoryRow[]) => buildBlocks(buildStepRows(rows)).map(describeBlock).join(" ");

  it("makes each LLM call a block, with the calls and subagents it started", () => {
    assert.equal(blocksOf(llm("a"), tool("t", "a"), llm("b"), tool("u", "b"), tool("v", "b")), "[a+t:a] [b+u+v:b]");
    assert.equal(blocksOf(llm("a"), group, tool("t", "a"), llm("b"), tool("u", "b")), "[a:a g:a t+t:a] [b+u:b]");
  });

  it("makes an expanded subagent's steps blocks of their own, inside the one that started it", () => {
    const steps = [child(llm("s")), child(tool("r", "s"))];
    assert.equal(blocksOf(llm("a"), group, ...steps, tool("t", "a"), llm("b")), "[a:a g:a [s+r:s] t+t:a] [b:b]");
  });

  it("does not put a call under another LLM call when a search hid its own", () => {
    assert.equal(blocksOf(llm("a"), tool("t", "a"), tool("u", "hidden")), "[a+t:a] [u+u:u]");
  });
});

describe("tool outputs", () => {
  it("read as text: parts joined, long text whole, an encoded image as its size", () => {
    const long = "a b ".repeat(1000);
    const image = { type: "image", source: { type: "base64", data: "iVBORw0KGgo".repeat(1000) } };
    assert.equal(toolOutputText([text("one"), text(long)]), `one\n${long}`);
    assert.equal(toolOutputText(long), long);
    assert.equal(toolOutputText(null), null);
    assert.match(
      toolOutputText([text("Took a screenshot"), image]) ?? "",
      /Took a screenshot[^]*<11000 base64 characters>/
    );
  });

  it("are found by the call's id in each provider's messages, not where it is only mentioned", () => {
    const anthropic = JSON.stringify(user([result("t1", "3 cats"), result("t2", [text("2 dogs")])]));
    const openai = JSON.stringify({ role: "tool", tool_call_id: "c1", content: "sunny" });
    assert.equal(findCallResult([openai, anthropic], "t2"), "2 dogs");
    assert.equal(findCallResult([anthropic, openai], "c1"), "sunny");
    assert.equal(findCallResult([JSON.stringify(user("what did t1 return?"))], "t1"), null);
  });
});
