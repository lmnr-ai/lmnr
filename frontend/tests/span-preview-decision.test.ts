import assert from "node:assert/strict";
import { afterEach, describe, it, mock } from "node:test";

import { decidePreviewKeys, previewCandidates } from "@/lib/actions/spans/previews/decision";

// The Decisions API's response shape: the AI SDK provider checks each answer is a complete distribution.
const answer = (answers: Record<string, { choice: string; confidence: number }>) =>
  mock.method(globalThis, "fetch", async (_url: string, init: RequestInit) => {
    const { questions } = JSON.parse(init.body as string) as { questions: Record<string, { criteria: object }> };
    const body = Object.entries(answers).map(([id, a]) => {
      const options = Object.keys(questions[id]?.criteria ?? { [a.choice]: "" });
      const rest = (1 - a.confidence) / Math.max(options.length - 1, 1);
      const probabilities = Object.fromEntries(options.map((o) => [o, o === a.choice ? a.confidence : rest]));
      return [id, { type: "choice", choice: a.choice, confidence: a.confidence, probabilities }];
    });
    return Response.json({
      answers: Object.fromEntries(body),
      usage: { total_input_tokens: 100, total_output_tokens: 0, total_tokens: 100 },
    });
  });

describe("previewCandidates", () => {
  it("keeps readable leaves and drops metadata, empty values, scalar arrays and nested maps", () => {
    const paths = previewCandidates({
      id: "call_1",
      type: "function",
      name: "plan",
      note: "",
      tags: ["a", "b"],
      tasks: { a: "x", b: "y", c: "z" },
      steps: [{ title: "Open settings" }],
    }).map((c) => c.path);
    assert.deepStrictEqual(paths, ["name", "steps.0.title"]);
  });

  it("reads flat arguments as a struct, at the root and under an arguments key", () => {
    const args = { ticker: "AAPL", start_date: "2026-01-01", interval: "1d" };
    assert.deepStrictEqual(
      previewCandidates(args).map((c) => c.path),
      ["ticker", "start_date", "interval"]
    );
    assert.deepStrictEqual(
      previewCandidates({ action: "update", params: args }).map((c) => c.path),
      ["action", "params.ticker", "params.start_date", "params.interval"]
    );
  });
});

describe("decidePreviewKeys", () => {
  afterEach(() => mock.restoreAll());

  it("decides tool-only, single-field and empty shapes without the API", async () => {
    const fetchMock = answer({});
    const decisions = await decidePreviewKeys(
      [
        { data: { query: "foo", summary: "Adds retry" }, variant: "llm_tool_only" },
        { data: { query: "foo", path: "a.ts" }, variant: "llm_tool_only" },
        { data: { id: "x", command: "git status" }, variant: "generic" },
        { data: { id: "x" }, variant: "generic" },
      ],
      "key"
    );
    assert.deepStrictEqual(
      decisions.map((d) => d.template),
      ["{{{summary}}}", null, "{{{command}}}", null]
    );
    assert.strictEqual(fetchMock.mock.callCount(), 0);
  });

  it("asks once for the rest and templates the chosen path", async () => {
    const fetchMock = answer({
      s0: { choice: "input.description", confidence: 0.93 },
      s1: { choice: "output.0.text", confidence: 0.8 },
    });
    const decisions = await decidePreviewKeys(
      [
        { data: { name: "Bash", input: { command: "ls", description: "List files" } }, name: "Bash" },
        { data: [{ output: [{ text: "hi" }], status: "done", step: 2 }] },
      ],
      "key"
    );
    assert.deepStrictEqual(decisions, [
      { template: "{{{input.description}}}", confidence: 0.93 },
      { template: "{{#.}}{{{output.0.text}}}{{/.}}", confidence: 0.8 },
    ]);
    assert.strictEqual(fetchMock.mock.callCount(), 1);
    const body = JSON.parse(fetchMock.mock.calls[0].arguments[1]?.body as string);
    assert.deepStrictEqual(Object.keys(body.questions.s0.criteria), ["name", "input.command", "input.description"]);
  });

  it("leaves asked shapes unresolved when the API fails or answers off the list", async () => {
    mock.method(globalThis, "fetch", async () => new Response("quota", { status: 429 }));
    const failed = await decidePreviewKeys([{ data: { a: "x", b: "y" } }], "key");
    assert.deepStrictEqual(failed, [{ template: null, confidence: null }]);

    mock.restoreAll();
    answer({ s0: { choice: "c", confidence: 0.9 } });
    const offList = await decidePreviewKeys([{ data: { a: "x", b: "y" } }], "key");
    assert.deepStrictEqual(offList, [{ template: null, confidence: null }]);
  });
});
