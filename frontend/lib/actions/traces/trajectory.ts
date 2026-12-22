import { z } from "zod/v4";

import { executeQuery, type SqlActor } from "@/lib/actions/sql";
import { linkToolCalls, parseTrajectorySteps, type TrajectoryToolSpan, tryParse } from "@/lib/traces/trajectory";
import { buildTrajectoryItems, type TrajectoryView, withRepeatedOutputs } from "@/lib/traces/trajectory-view";

const SpanSchema = z.object({ spanId: z.string(), startTime: z.number() });

export const GetTrajectoryViewSchema = z.object({
  projectId: z.guid(),
  traceId: z.guid(),
  /** The trace's finished LLM / CACHED spans, for their start times. */
  llmSpans: z.array(SpanSchema.extend({ nested: z.boolean().optional() })),
  /** The trace's TOOL spans, to link tool calls to. */
  toolSpans: z.array(SpanSchema.extend({ callId: z.string().optional() })),
});

const withInputs = (toolSpans: TrajectoryToolSpan[], rows: { span_id: string; input: string }[]) => {
  const inputs = new Map(rows.map((row) => [row.span_id, row.input]));
  return toolSpans.map((span) => {
    const input = inputs.get(span.spanId);
    return input ? { ...span, input: tryParse(input) } : span;
  });
};

// Bigger messages (an inline image, a huge file) are not read: the view only says that they are there.
const MAX_MESSAGE_BYTES = 1024 * 1024;

// Everything but system prompts and tool definitions; `other` covers inputs only their content can classify. The view
// drops this trace's outputs where they are resent, so an assistant turn still in a span's input predates the trace
// (a chat session's earlier turns): that input is kept only after it, unless it is the last input (a prefill). Tool
// results are only returned to the window, which needs them so the turn before a span's trailing results is not taken
// for a prefill; an output loads when its call opens (`getToolOutput`).
const MESSAGES_QUERY = `
  SELECT message_index, span_id, toUInt8(is_output) AS output, position, role, content
  FROM (
    SELECT message_index, span_id, is_output, position, role,
      if(role = 'tool' OR length(message) > ${MAX_MESSAGE_BYTES}, '', message) AS content,
      max(if(is_output, -1, toInt64(position))) OVER (PARTITION BY span_id) AS last_input,
      max(if(NOT is_output AND role = 'assistant', toInt64(position), -1)) OVER (PARTITION BY span_id) AS last_assistant
    FROM trajectory_messages
    WHERE trace_id = {traceId: UUID} AND role IN ('user', 'assistant', 'tool', 'other')
  )
  WHERE role != 'tool' AND (is_output OR last_assistant = last_input OR position > last_assistant)
  ORDER BY message_index
`;

// The size of an output comes from its preview, plus what a large one's says was cut (`…[+N chars]…`): `output` itself
// would read every large output of the trace.
const TOOL_SPANS_QUERY = `
  SELECT span_id, input_preview AS input,
    length(output_preview)
      + arraySum(arrayMap(n -> toUInt64(n), extractAll(output_preview, '…[[][+]([0-9]+) chars'))) AS output_length
  FROM spans
  WHERE trace_id = {traceId: UUID} AND span_type = 'TOOL'
`;

const LLM_OUTPUTS_QUERY = `
  SELECT span_id, output
  FROM spans
  WHERE trace_id = {traceId: UUID} AND span_id IN {spanIds: Array(UUID)}
`;

interface MessageRow {
  message_index: number;
  span_id: string;
  output: number;
  position: number;
  role: string;
  content: string;
}

/**
 * The trajectory view's rows: the trace's conversation, with the start of each LLM call's output and of its calls'
 * arguments. Nothing here waits on the preview pipeline, which sometimes calls an LLM.
 */
export const getTrajectoryView = async (
  input: z.infer<typeof GetTrajectoryViewSchema>,
  options: { actor?: SqlActor } = {}
): Promise<TrajectoryView> => {
  const { projectId, traceId, llmSpans, toolSpans } = GetTrajectoryViewSchema.parse(input);
  const [rows, toolRows] = await Promise.all([
    executeQuery<MessageRow>({ query: MESSAGES_QUERY, parameters: { traceId }, projectId }, { actor: options.actor }),
    executeQuery<{ span_id: string; input: string; output_length: number }>(
      { query: TOOL_SPANS_QUERY, parameters: { traceId }, projectId },
      { actor: options.actor }
    ),
  ]);
  const hasOutput = new Set(rows.flatMap((r) => (Number(r.output) === 1 ? [r.span_id] : [])));
  const withoutOutput = llmSpans.filter((span) => !span.nested && !hasOutput.has(span.spanId));
  const repeated =
    withoutOutput.length > 0
      ? await executeQuery<{ span_id: string; output: string }>(
          {
            query: LLM_OUTPUTS_QUERY,
            parameters: { traceId, spanIds: withoutOutput.map((span) => span.spanId) },
            projectId,
          },
          { actor: options.actor }
        )
      : [];
  const messages = withRepeatedOutputs(
    rows.map((r) => ({
      messageIndex: Number(r.message_index),
      spanId: r.span_id,
      isOutput: Number(r.output) === 1,
      position: Number(r.position),
      role: r.role,
      message: r.content,
    })),
    repeated.map((r) => ({ spanId: r.span_id, output: r.output })),
    llmSpans
  );
  const outputs = messages.filter((row) => row.isOutput && row.message !== "");
  const steps = linkToolCalls(parseTrajectorySteps(outputs), llmSpans, withInputs(toolSpans, toolRows));
  const items = buildTrajectoryItems(messages, steps);
  const sizes = new Map(toolRows.map((row) => [row.span_id, Number(row.output_length)]));
  for (const item of items) {
    if (item.kind === "tool" && item.spanId) item.outputLength = sizes.get(item.spanId);
  }
  return { items };
};
