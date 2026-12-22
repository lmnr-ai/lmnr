import { z } from "zod/v4";

import { type AgentNamesResult, resolveAgentNames } from "@/lib/actions/spans/previews/agent-names";
import { type ResolveOptions, resolvePreviews } from "@/lib/actions/spans/previews/resolve";
import { executeQuery, type SqlActor } from "@/lib/actions/sql";
import {
  assembleTranscriptTrajectory,
  linkToolCalls,
  parseTrajectorySteps,
  planRequestedPreviews,
  planTrajectoryPreviews,
  trajectoryPreviews,
  type TrajectoryToolSpan,
  type TranscriptTrajectory,
  tryParse,
} from "@/lib/traces/trajectory";
import { buildTrajectoryItems, type TrajectoryView, withRepeatedOutputs } from "@/lib/traces/trajectory-view";

const SpanSchema = z.object({ spanId: z.string(), name: z.string(), startTime: z.number() });

export const GetTranscriptTrajectorySchema = z.object({
  projectId: z.guid(),
  traceId: z.guid(),
  /** The trace's finished LLM / CACHED spans, for their start times and names. */
  llmSpans: z.array(SpanSchema.extend({ nested: z.boolean().optional() })),
  /** The trace's TOOL spans, to link tool calls to. */
  toolSpans: z.array(SpanSchema.extend({ callId: z.string().optional() })),
});

// Outputs only: the role filter becomes the view's `roles` argument, so inputs, system prompts and tool results are
// not looked up. Every output is `assistant` in the view.
const OUTPUTS_QUERY = `
  SELECT span_id, position, message
  FROM trajectory_messages
  WHERE trace_id = {traceId: UUID} AND is_output AND role = 'assistant'
  ORDER BY message_index
`;

type Options = ResolveOptions & { actor?: SqlActor };

interface OutputRow {
  span_id: string;
  position: number;
  message: string;
}

const outputRowOf = (row: OutputRow) => ({
  spanId: row.span_id,
  position: Number(row.position),
  message: row.message,
});

const TOOL_INPUTS_QUERY = `
  SELECT span_id, input_preview AS input
  FROM spans
  WHERE trace_id = {traceId: UUID} AND span_type = 'TOOL'
`;

const withInputs = (toolSpans: TrajectoryToolSpan[], rows: { span_id: string; input: string }[]) => {
  const inputs = new Map(rows.map((row) => [row.span_id, row.input]));
  return toolSpans.map((span) => {
    const input = inputs.get(span.spanId);
    return input ? { ...span, input: tryParse(input) } : span;
  });
};

/** Renders planned texts through the span preview pipeline. */
const renderPreviews = async (
  { rawSpans, spanTypes }: ReturnType<typeof planTrajectoryPreviews>,
  projectId: string,
  { skipGeneration }: Options
) => {
  if (rawSpans.length === 0) return {};
  const spanIds = rawSpans.map((span) => span.spanId);
  return resolvePreviews(rawSpans, spanIds, spanTypes, projectId, { skipGeneration });
};

/**
 * The transcript's row previews from the trajectory: each LLM call's output and each tool call's arguments, rendered
 * by the same pipeline as span previews. Spans it does not cover keep the span previews.
 */
export const getTranscriptTrajectory = async (
  input: z.infer<typeof GetTranscriptTrajectorySchema>,
  options: Options = {}
): Promise<TranscriptTrajectory> => {
  const { projectId, traceId, llmSpans, toolSpans } = GetTranscriptTrajectorySchema.parse(input);
  const [rows, inputRows] = await Promise.all([
    executeQuery<OutputRow>({ query: OUTPUTS_QUERY, parameters: { traceId }, projectId }, { actor: options.actor }),
    // Spans with their call's id need no input to be linked.
    toolSpans.every((span) => span.callId)
      ? []
      : executeQuery<{ span_id: string; input: string }>(
          { query: TOOL_INPUTS_QUERY, parameters: { traceId }, projectId },
          { actor: options.actor }
        ),
  ]);
  const steps = linkToolCalls(parseTrajectorySteps(rows.map(outputRowOf)), llmSpans, withInputs(toolSpans, inputRows));
  const plan = planTrajectoryPreviews(steps, llmSpans, toolSpans);
  return assembleTranscriptTrajectory(steps, await renderPreviews(plan, projectId, options));
};

export const GetTrajectoryPreviewsSchema = z.object({
  projectId: z.guid(),
  traceId: z.guid(),
  steps: z.array(z.object({ spanId: z.string(), name: z.string() })).max(500),
  /** Subagents to name, by their first LLM span. */
  promptHashes: z.record(z.string(), z.string()).optional(),
});

const REQUESTED_OUTPUTS_QUERY = `
  SELECT span_id, position, message
  FROM trajectory_messages
  WHERE trace_id = {traceId: UUID} AND is_output AND role = 'assistant' AND span_id IN {spanIds: Array(UUID)}
  ORDER BY message_index
`;

/**
 * The trajectory view's rendered text for the structured outputs on screen (`trajectoryPreviews`), and generated names
 * for its subagents.
 */
export const getTrajectoryPreviews = async (
  input: z.infer<typeof GetTrajectoryPreviewsSchema>,
  options: Options = {}
): Promise<{ previews: Record<string, string>; agentNames?: AgentNamesResult }> => {
  const { projectId, traceId, steps: requests, promptHashes } = GetTrajectoryPreviewsSchema.parse(input);
  const agentNames = promptHashes
    ? await resolveAgentNames(promptHashes, traceId, projectId, options.skipGeneration)
    : undefined;
  if (requests.length === 0) return { previews: {}, agentNames };
  const rows = await executeQuery<OutputRow>(
    {
      query: REQUESTED_OUTPUTS_QUERY,
      parameters: { traceId, spanIds: [...new Set(requests.map((r) => r.spanId))] },
      projectId,
    },
    { actor: options.actor }
  );
  const steps = parseTrajectorySteps(rows.map(outputRowOf));
  const rendered = await renderPreviews(planRequestedPreviews(steps, requests), projectId, options);
  return { previews: trajectoryPreviews(steps, rendered), agentNames };
};

// Bigger messages (a huge file read, an inline image) are not read: the view shows a clipped preview anyway.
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
 * The trajectory view's rows: the trace's conversation, with each LLM call's output as raw text and the start of its
 * calls' arguments. Rendering waits on the preview pipeline (sometimes an LLM call), so the client loads that text
 * for the rows on screen through `getTrajectoryPreviews`.
 */
export const getTrajectoryView = async (
  input: z.infer<typeof GetTranscriptTrajectorySchema>,
  options: { actor?: SqlActor } = {}
): Promise<TrajectoryView> => {
  const { projectId, traceId, llmSpans, toolSpans } = GetTranscriptTrajectorySchema.parse(input);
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
