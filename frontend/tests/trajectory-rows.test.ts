import assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  buildTrajectoryOutline,
  flattenTrajectory,
  isTrajectoryIncomplete,
  parseTrajectory,
  type TrajectoryContext,
  type TrajectoryElement,
  type TrajectoryRow,
  trajectoryRunStart,
} from "@/lib/traces/trajectory";

const el = (
  span: string,
  role: TrajectoryElement["role"],
  message: unknown,
  isOutput = false,
  position = 0
): TrajectoryElement => ({ span_id: span, is_output: isOutput, position, role, message });

const context = (overrides: Partial<TrajectoryContext> = {}): TrajectoryContext => ({
  agentInput: null,
  spanGroups: new Map(),
  toolSpans: [],
  spanStartTimes: new Map(),
  ...overrides,
});

const rowsOf = (
  elements: TrajectoryElement[],
  ctx: Partial<TrajectoryContext> = {},
  showHistory = false,
  expanded: string[] = []
) => flattenTrajectory(buildTrajectoryOutline(parseTrajectory(elements), context(ctx)), showHistory, new Set(expanded));

const describeRow = (r: TrajectoryRow) => {
  switch (r.kind) {
    case "history":
      return `history:${r.count}`;
    case "history-message":
      return `${r.role}:${r.text}`;
    case "input":
      return `input:${r.text}`;
    case "group":
      return `group:${r.group.name}`;
    case "user":
      return `user:${r.text}`;
    case "step":
      return `step:${r.spanId}:${r.text ?? (r.reasoning ? `(${r.reasoning})` : "")}${r.toolCalls.map((c) => ` ${c.name}(${c.args})`).join("")}`;
  }
};
const describeRows = (rows: TrajectoryRow[]) => rows.map(describeRow);

describe("trajectoryRunStart", () => {
  it("starts a single-turn trace at its first message", () => {
    const messages = parseTrajectory([
      el("a", "system", { role: "system", content: "s" }),
      el("a", "user", { role: "user", content: "u" }, false, 1),
      el("a", "assistant", { role: "assistant", content: "x" }, true),
    ]);
    assert.equal(trajectoryRunStart(messages), 0);
  });

  it("starts a later chat turn at its new user message", () => {
    const messages = parseTrajectory([
      el("a", "user", { role: "user", content: "u1" }, false, 1),
      el("a", "assistant", { role: "assistant", content: "a1" }, false, 2),
      el("a", "user", { role: "user", content: "u2" }, false, 3),
      el("a", "assistant", { role: "assistant", content: "a2" }, true),
    ]);
    assert.equal(trajectoryRunStart(messages), 2);
  });
});

describe("buildTrajectoryOutline", () => {
  const chat = [
    el("a", "tool_definitions", [{ name: "search" }]),
    el("a", "system", { role: "system", content: "s" }),
    el("a", "user", { role: "user", content: "u1" }, false, 1),
    el("a", "assistant", { role: "assistant", content: "a1" }, false, 2),
    el("a", "user", { role: "user", content: "u2" }, false, 3),
    el("a", "assistant", { role: "assistant", content: "a2" }, true),
  ];

  it("shows the trace's agent input in place of the task, and one step per call", () => {
    assert.deepEqual(describeRows(rowsOf(chat, { agentInput: "the task" })), [
      "history:2",
      "input:the task",
      "step:a:a2",
    ]);
  });

  it("shows no input row without an agent input, and never the task message", () => {
    assert.deepEqual(describeRows(rowsOf(chat)), ["history:2", "step:a:a2"]);
  });

  it("skips the opening user messages even when a helper call answers first", () => {
    // Claude Code names the conversation before the agent's first call.
    const rows = rowsOf(
      [
        el("title", "user", { role: "user", content: "name this conversation" }),
        el("agent", "user", { role: "user", content: "do the task" }),
        el("title", "assistant", { role: "assistant", content: '{"title":"Task"}' }, true),
        el("agent", "assistant", { role: "assistant", content: "done" }, true),
      ],
      { agentInput: "do the task" }
    );
    assert.deepEqual(describeRows(rows), ["input:do the task", 'step:title:{"title":"Task"}', "step:agent:done"]);
  });

  it("unfolds replayed history on demand", () => {
    assert.deepEqual(describeRows(rowsOf(chat, {}, true)), ["history:2", "user:u1", "assistant:a1", "step:a:a2"]);
  });

  it("reads an OpenAI choice output and its tool calls", () => {
    const rows = rowsOf([
      el("a", "user", { role: "user", content: "hi" }),
      el(
        "a",
        "assistant",
        {
          index: 0,
          message: {
            role: "assistant",
            content: "looking",
            tool_calls: [{ id: "c1", type: "function", function: { name: "search", arguments: '{"query":"cats"}' } }],
          },
          finish_reason: "tool_calls",
        },
        true
      ),
      el("b", "tool", { role: "tool", tool_call_id: "c1", content: "many cats" }, false, 2),
      el("b", "assistant", { role: "assistant", content: "found cats" }, true),
    ]);
    assert.deepEqual(describeRows(rows), ["step:a:looking search(cats)", "step:b:found cats"]);
  });

  it("skips Anthropic tool results but keeps a new user message", () => {
    const rows = rowsOf([
      el("a", "user", { role: "user", content: "go" }),
      el(
        "a",
        "assistant",
        {
          role: "assistant",
          content: [{ type: "tool_use", id: "t1", name: "ls", input: { path: "src/", all: true } }],
        },
        true
      ),
      el(
        "b",
        "user",
        { role: "user", content: [{ type: "tool_result", tool_use_id: "t1", content: "a.txt" }] },
        false,
        2
      ),
      el("b", "assistant", { role: "assistant", content: [{ type: "text", text: "one file" }] }, true),
      el("c", "user", { role: "user", content: "now delete it" }, false, 4),
      el("c", "assistant", { role: "assistant", content: [{ type: "text", text: "deleted" }] }, true),
    ]);
    assert.deepEqual(describeRows(rows), [
      "step:a: ls(path: src/, all: true)",
      "step:b:one file",
      "user:now delete it",
      "step:c:deleted",
    ]);
  });

  it("shows a user message Claude Code resent with its cache marker moved only once", () => {
    const notice = { type: "text", text: "also check A" };
    const rows = rowsOf([
      el("a", "user", { role: "user", content: "go" }),
      el("a", "assistant", { role: "assistant", content: [{ type: "text", text: "started" }] }, true),
      el("b", "user", { role: "user", content: [{ ...notice, cache_control: { type: "ephemeral" } }] }, false, 2),
      el("b", "assistant", { role: "assistant", content: [{ type: "text", text: "A is done" }] }, true),
      el("c", "user", { role: "user", content: [notice] }, false, 2),
      el("c", "user", { role: "user", content: [{ type: "text", text: "and B" }] }, false, 4),
      el("c", "assistant", { role: "assistant", content: [{ type: "text", text: "B is done" }] }, true),
    ]);
    assert.deepEqual(describeRows(rows), [
      "step:a:started",
      "user:also check A",
      "step:b:A is done",
      "user:and B",
      "step:c:B is done",
    ]);
  });

  it("does not show what Claude Code injects into user turns", () => {
    const reminder = (text: string) => ({ type: "text", text: `<system-reminder>\n${text}\n</system-reminder>\n` });
    const rows = rowsOf([
      el("a", "user", { role: "user", content: "go" }),
      el("a", "assistant", { role: "assistant", content: [{ type: "text", text: "started" }] }, true),
      el(
        "b",
        "user",
        {
          role: "user",
          content: [
            reminder("<tools-used-before-summary>Bash</tools-used-before-summary>"),
            {
              ...reminder("[SYSTEM NOTIFICATION - NOT USER INPUT]\n<task-notification>A done</task-notification>"),
              cache_control: { type: "ephemeral" },
            },
          ],
        },
        false,
        2
      ),
      el("b", "assistant", { role: "assistant", content: [{ type: "text", text: "A is done" }] }, true),
      el(
        "c",
        "user",
        {
          role: "user",
          content: [{ type: "text", text: "<system-reminder>\ntodo list is empty\n</system-reminder>\nnow B" }],
        },
        false,
        4
      ),
      el("c", "assistant", { role: "assistant", content: [{ type: "text", text: "B is done" }] }, true),
    ]);
    assert.deepEqual(describeRows(rows), ["step:a:started", "step:b:A is done", "user:now B", "step:c:B is done"]);
  });

  it("does not show a resent copy of the opening task or of folded history", () => {
    const cached = (text: string) => ({
      role: "user",
      content: [{ type: "text", text, cache_control: { type: "ephemeral" } }],
    });
    const plain = (text: string) => ({ role: "user", content: [{ type: "text", text }] });
    const rows = rowsOf(
      [
        el("a", "user", cached("earlier question")),
        el("a", "assistant", { role: "assistant", content: [{ type: "text", text: "earlier answer" }] }, false, 1),
        el("a", "user", cached("the task"), false, 2),
        el("a", "assistant", { role: "assistant", content: [{ type: "text", text: "working" }] }, true),
        el("b", "user", plain("earlier question")),
        el("b", "user", plain("the task"), false, 2),
        el("b", "assistant", { role: "assistant", content: [{ type: "text", text: "done" }] }, true),
      ],
      { agentInput: "the task" }
    );
    assert.deepEqual(describeRows(rows), ["history:2", "input:the task", "step:a:working", "step:b:done"]);
  });

  it("shows the thinking of a step that only called tools", () => {
    const rows = rowsOf([
      el("a", "user", { role: "user", parts: [{ text: "log in" }] }),
      el(
        "a",
        "assistant",
        {
          content: {
            role: "model",
            parts: [
              { text: "The login button is element 3.", thought: true },
              { function_call: { name: "click", args: { index: 3 } }, thought_signature: "sig" },
            ],
          },
          finish_reason: "STOP",
        },
        true
      ),
      el("b", "user", { role: "user", content: "next" }, false, 2),
      el(
        "b",
        "assistant",
        {
          role: "assistant",
          content: [
            { type: "thinking", thinking: "", signature: "sig" },
            { type: "text", text: "Logged in." },
          ],
        },
        true
      ),
    ]);
    assert.deepEqual(describeRows(rows), [
      "step:a:(The login button is element 3.) click(index: 3)",
      "user:next",
      "step:b:Logged in.",
    ]);
  });

  it("links tool calls to their TOOL spans by call id, else by name in order", () => {
    const call = (id: string, name: string) => ({ id, type: "function", function: { name, arguments: "{}" } });
    const rows = rowsOf(
      [
        el("a", "user", { role: "user", content: "go" }),
        el(
          "a",
          "assistant",
          { role: "assistant", content: null, tool_calls: [call("c1", "read"), call("c2", "read"), call("c3", "ls")] },
          true
        ),
      ],
      {
        spanStartTimes: new Map([["a", 100]]),
        toolSpans: [
          { spanId: "old-read", name: "read", startTime: 50 },
          { spanId: "t-ls", name: "execute_tool ls", startTime: 210 },
          { spanId: "t-read-1", name: "read", startTime: 200 },
          { spanId: "t-read-2", name: "read", callId: "c2", startTime: 220 },
        ].sort((x, y) => x.startTime - y.startTime),
      }
    );
    const step = rows.find((r) => r.kind === "step");
    assert.deepEqual(step?.kind === "step" && step.toolCalls.map((c) => c.spanId), ["t-read-1", "t-read-2", "t-ls"]);
  });

  describe("subagents", () => {
    const research = { groupId: "group-x", name: "research", toolSpanId: "t-research" };
    const review = { groupId: "group-y", name: "review", toolSpanId: "t-review" };
    const groups = new Map([
      ["s1", research],
      ["s2", research],
      ["r1", review],
      ["r2", review],
    ]);
    // Two subagents running in parallel: their calls interleave.
    const run = [
      el("main", "user", { role: "user", content: "go" }),
      el("main", "assistant", { role: "assistant", content: "spawn" }, true),
      el("s1", "user", { role: "user", content: "find" }),
      el("r1", "user", { role: "user", content: "check" }),
      el("s1", "assistant", { role: "assistant", content: "found 1" }, true),
      el("r1", "assistant", { role: "assistant", content: "checked 1" }, true),
      el("s2", "assistant", { role: "assistant", content: "found 2" }, true),
      el("r2", "assistant", { role: "assistant", content: "checked 2" }, true),
      el("main2", "assistant", { role: "assistant", content: "done" }, true),
    ];

    it("gives each subagent one card, with its first input and last output", () => {
      const rows = rowsOf(run, { spanGroups: groups });
      assert.deepEqual(describeRows(rows), ["step:main:spawn", "group:research", "group:review", "step:main2:done"]);
      const cards = rows.filter((r) => r.kind === "group");
      assert.deepEqual(
        cards.map((c) => c.kind === "group" && [c.input, c.output]),
        [
          ["find", "found 2"],
          ["check", "checked 2"],
        ]
      );
    });

    it("lists an open subagent's rows under its card, closing the card on the last one", () => {
      const rows = rowsOf(run, { spanGroups: groups }, false, ["group-y"]);
      assert.deepEqual(describeRows(rows), [
        "step:main:spawn",
        "group:research",
        "group:review",
        "user:check",
        "step:r1:checked 1",
        "step:r2:checked 2",
        "step:main2:done",
      ]);
      assert.deepEqual(
        rows.map((r) => (r.kind === "user" || r.kind === "step" ? [r.group?.name ?? null, r.groupEnd] : null)),
        [[null, false], null, null, ["review", false], ["review", false], ["review", true], [null, false]]
      );
    });

    it("places a subagent's card after the step that spawned it, even when the subagent started first", () => {
      // Tool calls are parsed while the model streams, so both subagents run a call before the spawning step ends.
      const spawn = (id: string) => ({ type: "tool_use", id, name: "Agent", input: { description: id } });
      const rows = rowsOf(
        [
          el("main", "user", { role: "user", content: "go" }),
          el("s1", "user", { role: "user", content: "find" }),
          el("r1", "user", { role: "user", content: "check" }),
          el("s1", "assistant", { role: "assistant", content: "found 1" }, true),
          el("main", "assistant", { role: "assistant", content: [spawn("research"), spawn("review")] }, true),
          el("r1", "assistant", { role: "assistant", content: "checked 1" }, true),
          el("main2", "assistant", { role: "assistant", content: "done" }, true),
        ],
        {
          spanGroups: groups,
          spanStartTimes: new Map([["main", 100]]),
          toolSpans: [
            { spanId: "t-research", name: "Agent", callId: "research", startTime: 110 },
            { spanId: "t-review", name: "Agent", callId: "review", startTime: 120 },
          ],
        }
      );
      assert.deepEqual(describeRows(rows), [
        "step:main: Agent(research) Agent(review)",
        "group:research",
        "group:review",
        "step:main2:done",
      ]);
    });
  });
});

describe("isTrajectoryIncomplete", () => {
  const calls = (n: number) =>
    parseTrajectory(
      Array.from({ length: n }, (_, i) => el(`s${i}`, "assistant", { role: "assistant", content: `a${i}` }, true))
    );

  it("is complete when most calls contributed a message", () => {
    assert.equal(isTrajectoryIncomplete(calls(8), 10), false);
  });

  it("is incomplete when empty or unreadable", () => {
    assert.equal(isTrajectoryIncomplete([], 3), true);
    assert.equal(isTrajectoryIncomplete(parseTrajectory([el("a", "user", null)]), 1), true);
  });

  it("is incomplete when far fewer calls than the trace made show up", () => {
    assert.equal(isTrajectoryIncomplete(calls(4), 10), true);
  });

  it("never flags a trace without LLM calls", () => {
    assert.equal(isTrajectoryIncomplete([], 0), false);
  });
});
