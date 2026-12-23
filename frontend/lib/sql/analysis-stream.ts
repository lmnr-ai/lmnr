/** What a SQL query with `signal()` answers when it can't run yet: a 409 with the counts. */
export interface AnalysisRequired {
  code: "analysis_required";
  error: string;
  traces: number;
  tracesToAnalyze: number;
  questions: number;
}

export interface AnalysisProgress {
  id: string;
  doneRuns: number;
  failedRuns: number;
  /** Done runs whose trace has nothing to analyze (no LLM calls): `null`, not asked again. */
  unanswerableRuns: number;
  totalRuns: number;
}

/** One line of an accepted analysis' NDJSON stream. */
export type AnalysisEvent =
  | { type: "analysis"; id: string; totalRuns: number }
  | { type: "progress"; doneRuns: number; failedRuns: number; unanswerableRuns?: number; totalRuns: number }
  /** The query's rows so far, while the analysis runs: unanswered questions read as null. */
  | { type: "preview"; data: Record<string, unknown>[] }
  | { type: "rows"; data: Record<string, unknown>[] }
  | { type: "done"; id: string; status: string; unanswerableRuns?: number }
  | { type: "error"; error: string };

export const isAnalysisRequired = (body: unknown): body is AnalysisRequired =>
  typeof body === "object" && body !== null && (body as { code?: unknown }).code === "analysis_required";

/**
 * Whether a query may call `signal()`, so its request may start or attach to an analysis. Any
 * mention counts: a comment can sit between the name and `(`, and a false match costs little.
 */
export const callsSignal = (query: string) => /\bsignal\b/i.test(query);

export const isAnalysisStream = (response: Response) =>
  response.headers.get("content-type")?.includes("application/x-ndjson") ?? false;

/** Splits a byte stream into NDJSON lines, parsing each as it completes. */
export async function* readNdjson<T>(body: ReadableStream<Uint8Array>): AsyncGenerator<T> {
  const reader = body.getReader();
  const decoder = new TextDecoder();
  let buffered = "";
  while (true) {
    const { done, value } = await reader.read();
    buffered += decoder.decode(value, { stream: !done });
    const lines = buffered.split("\n");
    buffered = lines.pop() ?? "";
    for (const line of lines) {
      if (line.trim()) yield JSON.parse(line) as T;
    }
    if (done) break;
  }
  if (buffered.trim()) yield JSON.parse(buffered) as T;
}

interface AnalysisHandlers {
  onProgress: (progress: AnalysisProgress) => void;
  /** The rows answered so far; the analysis is still running. */
  onPreview?: (rows: Record<string, unknown>[]) => void;
  /** The analysis ended `cancelled` or `expired`: its unanswered questions read as null. */
  onUnfinished: (status: string) => void;
  /** Some runs found nothing to analyze in their trace; their answers read as null. */
  onUnanswerable: (runs: number) => void;
}

/**
 * Follows an accepted analysis to its end and returns the query's rows. A stream that ends
 * without `done` was cut off, so its rows (if any) are not the result.
 */
export const followAnalysis = async (
  body: ReadableStream<Uint8Array>,
  { onProgress, onPreview, onUnfinished, onUnanswerable }: AnalysisHandlers
): Promise<Record<string, unknown>[]> => {
  let id: string | null = null;
  let rows: Record<string, unknown>[] = [];
  for await (const event of readNdjson<AnalysisEvent>(body)) {
    if (event.type === "analysis") {
      id = event.id;
      onProgress({ id, doneRuns: 0, failedRuns: 0, unanswerableRuns: 0, totalRuns: event.totalRuns });
    } else if (event.type === "progress" && id) {
      const { doneRuns, failedRuns, unanswerableRuns = 0, totalRuns } = event;
      onProgress({ id, doneRuns, failedRuns, unanswerableRuns, totalRuns });
    } else if (event.type === "preview") {
      onPreview?.(event.data);
    } else if (event.type === "rows") {
      rows = event.data;
    } else if (event.type === "error") {
      throw new Error(event.error);
    } else if (event.type === "done") {
      if (event.status !== "completed") onUnfinished(event.status);
      if (event.unanswerableRuns) onUnanswerable(event.unanswerableRuns);
      return rows;
    }
  }
  throw new Error(
    "The connection closed before the query finished. The analysis keeps running; run the query again to see its results."
  );
};
