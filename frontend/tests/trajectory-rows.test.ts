import assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  buildTrajectoryRows,
  isTrajectoryIncomplete,
  parseTrajectory,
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

const kinds = (rows: TrajectoryRow[]) =>
  rows.map((r) => (r.kind === "message" ? `${r.kind}:${r.role}` : `history:${r.count}`));

describe("trajectoryRunStart", () => {
  it("starts a single-turn trace at its system prompt", () => {
    const messages = parseTrajectory([
      el("a", "system", { role: "system", content: "s" }),
      el("a", "user", { role: "user", content: "u" }, false, 1),
      el("a", "assistant", { role: "assistant", content: "x" }, true),
    ]);
    assert.equal(trajectoryRunStart(messages), 0);
  });

  it("starts a later chat turn at its new user message", () => {
    const messages = parseTrajectory([
      el("a", "system", { role: "system", content: "s" }),
      el("a", "user", { role: "user", content: "u1" }, false, 1),
      el("a", "assistant", { role: "assistant", content: "a1" }, false, 2),
      el("a", "user", { role: "user", content: "u2" }, false, 3),
      el("a", "assistant", { role: "assistant", content: "a2" }, true),
    ]);
    assert.equal(trajectoryRunStart(messages), 3);
  });
});

describe("buildTrajectoryRows", () => {
  const chat = parseTrajectory([
    el("a", "tool_definitions", [{ name: "search" }]),
    el("a", "system", { role: "system", content: "s" }),
    el("a", "user", { role: "user", content: "u1" }, false, 1),
    el("a", "assistant", { role: "assistant", content: "a1" }, false, 2),
    el("a", "user", { role: "user", content: "u2" }, false, 3),
    el("a", "assistant", { role: "assistant", content: "a2" }, true),
  ]);

  it("folds replayed history but keeps the system prompt, and drops tool definitions", () => {
    const rows = buildTrajectoryRows(chat, new Map(), false);
    assert.deepEqual(kinds(rows), ["message:system", "history:2", "message:user", "message:assistant"]);
  });

  it("shows the history when expanded, after its toggle", () => {
    const rows = buildTrajectoryRows(chat, new Map(), true);
    assert.deepEqual(kinds(rows), [
      "message:system",
      "history:2",
      "message:user",
      "message:assistant",
      "message:user",
      "message:assistant",
    ]);
  });

  it("parses an OpenAI choice output with its span side", () => {
    const rows = buildTrajectoryRows(
      parseTrajectory([
        el("a", "user", { role: "user", content: "hi" }),
        el(
          "a",
          "assistant",
          { index: 0, message: { role: "assistant", content: "hello" }, finish_reason: "stop" },
          true
        ),
      ]),
      new Map(),
      false
    );
    const output = rows[1];
    assert.equal(output.kind, "message");
    assert.equal(output.kind === "message" && output.segment.type, "openai");
  });

  it("marks the first row of each subagent run", () => {
    const groups = new Map([["sub", { groupId: "group-tool", name: "research" }]]);
    const rows = buildTrajectoryRows(
      parseTrajectory([
        el("main", "user", { role: "user", content: "go" }),
        el("main", "assistant", { role: "assistant", content: "spawn" }, true),
        el("sub", "user", { role: "user", content: "find" }),
        el("sub", "assistant", { role: "assistant", content: "found" }, true),
        el("main2", "assistant", { role: "assistant", content: "done" }, true),
      ]),
      groups,
      false
    );
    assert.deepEqual(
      rows.map((r) => (r.kind === "history" ? null : [r.group?.name ?? null, r.groupStart])),
      [
        [null, false],
        [null, false],
        ["research", true],
        ["research", false],
        [null, false],
      ]
    );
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
