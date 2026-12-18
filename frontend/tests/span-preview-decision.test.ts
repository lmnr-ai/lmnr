import assert from "node:assert/strict";
import { afterEach, describe, it, mock } from "node:test";

import { decidePreviewKeys, previewCandidates } from "@/lib/actions/spans/previews/decision";

const BLOB = "gAAAAABq337COZlmeksoUuRE8xCY9P0UwzkkOHD07Xk-FluS7X9wwq-pKEZSbDqqw-Ul6LJcnhs0h6VDCjqXoeSKp_sXmY2l";

// Answers shaped like the Decisions API's: the AI SDK provider rejects an incomplete distribution.
const mockDecisions = (choices: Record<string, string>) =>
  mock.method(globalThis, "fetch", async (_url: string, init: RequestInit) => {
    const { questions } = JSON.parse(init.body as string) as { questions: Record<string, { criteria: object }> };
    const answers = Object.entries(choices).map(([id, choice]) => {
      const options = Object.keys(questions[id].criteria);
      const probabilities = Object.fromEntries(
        options.map((o) => [o, o === choice ? 0.9 : 0.1 / (options.length - 1)])
      );
      return [id, { type: "choice", choice, confidence: 0.9, probabilities }];
    });
    return Response.json({
      answers: Object.fromEntries(answers),
      usage: { total_input_tokens: 1, total_output_tokens: 0, total_tokens: 1 },
    });
  });

describe("span preview decisions", () => {
  afterEach(() => mock.restoreAll());

  it("offers text fields only, reading tool arguments as a struct", () => {
    const paths = (data: unknown) => previewCandidates(data).map((c) => c.path);
    assert.deepStrictEqual(
      paths({
        id: "call_1",
        type: "function",
        name: "plan",
        note: "",
        extra: BLOB,
        count: 3,
        done: true,
        delta: { function_call: "None" },
        usage: { inference_geo: "us" },
        providerOptions: { openai: { itemId: "msg_1" } },
        tags: ["a", "b"],
        tasks: { a: "x", b: "y", c: "z" },
        steps: [{ title: "Open settings" }],
      }),
      ["name", "tags.0", "steps.0.title"]
    );
    assert.deepStrictEqual(paths({ ticker: "AAPL", start: "2026-01-01", interval: "1d" }), [
      "ticker",
      "start",
      "interval",
    ]);
    assert.deepStrictEqual(paths({ action: "update", params: { deal: "D-1", stage: "won", note: "Signed" } }), [
      "action",
      "params.deal",
      "params.stage",
      "params.note",
    ]);
  });

  it("decides obvious shapes in code and asks one call for the rest", async () => {
    const fetchMock = mockDecisions({ s4: "input.description", s5: "output.0.text" });
    const decisions = await decidePreviewKeys(
      [
        { data: { query: "foo", summary: "Adds retry" }, variant: "llm_tool_only" },
        { data: { query: "foo", path: "a.ts" }, variant: "llm_tool_only" },
        { data: { id: "x", command: "git status" } },
        { data: { id: "x" } },
        { data: { name: "Bash", input: { command: "ls", description: "List files" } }, name: "Bash" },
        { data: [{ output: [{ text: "hi" }], label: "greeting", status: "done", step: 2 }] },
      ],
      "key"
    );
    assert.deepStrictEqual(
      decisions.map((d) => d.template),
      ["{{{summary}}}", null, "{{{command}}}", null, "{{{input.description}}}", "{{#.}}{{{output.0.text}}}{{/.}}"]
    );
    assert.strictEqual(fetchMock.mock.callCount(), 1);
    const { questions } = JSON.parse(fetchMock.mock.calls[0].arguments[1]?.body as string);
    assert.deepStrictEqual(Object.keys(questions.s4.criteria), ["name", "input.command", "input.description"]);
  });

  it("leaves the asked shapes unresolved when the call fails", async () => {
    mock.method(globalThis, "fetch", async () => new Response("quota", { status: 429 }));
    const decisions = await decidePreviewKeys([{ data: { a: "x", b: "y" } }], "key");
    assert.deepStrictEqual(decisions, [{ template: null, confidence: null }]);
  });
});
