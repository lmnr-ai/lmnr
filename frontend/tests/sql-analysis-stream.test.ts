import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { type AnalysisProgress, followAnalysis, isAnalysisRequired, readNdjson } from "@/lib/sql/analysis-stream";

/** A byte stream that delivers `chunks` as written, so lines can split across reads. */
const streamOf = (chunks: string[]) =>
  new ReadableStream<Uint8Array>({
    start(controller) {
      const encoder = new TextEncoder();
      chunks.forEach((chunk) => controller.enqueue(encoder.encode(chunk)));
      controller.close();
    },
  });

describe("readNdjson", () => {
  it("parses lines split across chunks and a last line without a newline", async () => {
    const lines: unknown[] = [];
    for await (const line of readNdjson(streamOf(['{"a":', '1}\n{"b"', ":2}\n\n", '{"c":3}']))) {
      lines.push(line);
    }
    assert.deepEqual(lines, [{ a: 1 }, { b: 2 }, { c: 3 }]);
  });
});

describe("followAnalysis", () => {
  const lines = (...events: object[]) => streamOf(events.map((event) => `${JSON.stringify(event)}\n`));

  it("reports progress and returns the rows", async () => {
    const progress: AnalysisProgress[] = [];
    const rows = await followAnalysis(
      lines(
        { type: "analysis", id: "a1", totalRuns: 2 },
        { type: "progress", doneRuns: 1, failedRuns: 0, totalRuns: 2 },
        { type: "progress", doneRuns: 1, failedRuns: 1, totalRuns: 2 },
        { type: "rows", data: [{ frustrated: true }] },
        { type: "done", id: "a1", status: "completed" }
      ),
      {
        onProgress: (p) => progress.push(p),
        onUnfinished: () => assert.fail("completed"),
        onUnanswerable: () => assert.fail("none"),
      }
    );
    assert.deepEqual(rows, [{ frustrated: true }]);
    assert.deepEqual(progress.at(-1), { id: "a1", doneRuns: 1, failedRuns: 1, unanswerableRuns: 0, totalRuns: 2 });
  });

  it("passes previews on as they come and returns only the final rows", async () => {
    const previews: Record<string, unknown>[][] = [];
    const rows = await followAnalysis(
      lines(
        { type: "analysis", id: "a1", totalRuns: 2 },
        { type: "progress", doneRuns: 1, failedRuns: 0, totalRuns: 2 },
        { type: "preview", data: [{ frustrated: true }, { frustrated: null }] },
        { type: "rows", data: [{ frustrated: true }, { frustrated: false }] },
        { type: "done", id: "a1", status: "completed" }
      ),
      {
        onProgress: () => {},
        onPreview: (data) => previews.push(data),
        onUnfinished: () => assert.fail("completed"),
        onUnanswerable: () => assert.fail("none"),
      }
    );
    assert.deepEqual(previews, [[{ frustrated: true }, { frustrated: null }]]);
    assert.deepEqual(rows, [{ frustrated: true }, { frustrated: false }]);
  });

  it("names an analysis that ended unfinished and throws a streamed error", async () => {
    let unfinished = "";
    await followAnalysis(lines({ type: "rows", data: [] }, { type: "done", id: "a1", status: "cancelled" }), {
      onProgress: () => {},
      onUnfinished: (status) => (unfinished = status),
      onUnanswerable: () => {},
    });
    assert.equal(unfinished, "cancelled");

    await assert.rejects(
      followAnalysis(lines({ type: "error", error: "Query validation failed" }), {
        onProgress: () => {},
        onUnfinished: () => {},
        onUnanswerable: () => {},
      }),
      /Query validation failed/
    );
  });

  it("reports runs whose trace had nothing to analyze", async () => {
    let unanswerable = 0;
    await followAnalysis(
      lines(
        { type: "analysis", id: "a1", totalRuns: 3 },
        { type: "rows", data: [] },
        { type: "done", id: "a1", status: "completed", unanswerableRuns: 2 }
      ),
      { onProgress: () => {}, onUnfinished: () => assert.fail("completed"), onUnanswerable: (n) => (unanswerable = n) }
    );
    assert.equal(unanswerable, 2);
  });

  it("rejects a stream that ends without done", async () => {
    await assert.rejects(
      followAnalysis(
        lines(
          { type: "analysis", id: "a1", totalRuns: 2 },
          { type: "progress", doneRuns: 1, failedRuns: 0, totalRuns: 2 }
        ),
        { onProgress: () => {}, onUnfinished: () => {}, onUnanswerable: () => {} }
      ),
      /closed before the query finished/
    );
  });

  it("recognizes the 409 that asks to accept an analysis", () => {
    assert.ok(isAnalysisRequired({ code: "analysis_required", traces: 3 }));
    assert.ok(!isAnalysisRequired({ error: "Query validation failed" }));
  });
});
