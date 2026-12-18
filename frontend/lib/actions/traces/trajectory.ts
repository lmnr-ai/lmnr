import { z } from "zod/v4";

import { type ResolveOptions, resolvePreviews } from "@/lib/actions/spans/previews/resolve";
import { executeQuery, type SqlActor } from "@/lib/actions/sql";
import {
  assembleTranscriptTrajectory,
  linkToolCalls,
  parseTrajectorySteps,
  planRequestedPreviews,
  planTrajectoryPreviews,
  trajectoryPreviews,
  type TrajectoryLlmSpan,
  type TrajectoryOutputRow,
  type TrajectoryToolSpan,
  type TranscriptTrajectory,
} from "@/lib/traces/trajectory";
import { buildTrajectoryItems, type TrajectoryView } from "@/lib/traces/trajectory-view";

const SpanSchema = z.object({ spanId: z.string(), name: z.string(), startTime: z.number() });

export const GetTranscriptTrajectorySchema = z.object({
  projectId: z.guid(),
  traceId: z.guid(),
  /** The trace's finished LLM / CACHED spans, for their start times and names. */
  llmSpans: z.array(SpanSchema),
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

/** Parses the outputs into steps, links their calls to TOOL spans, and renders their text through the preview pipeline. */
const renderSteps = async (
  outputs: TrajectoryOutputRow[],
  llmSpans: TrajectoryLlmSpan[],
  toolSpans: TrajectoryToolSpan[],
  projectId: string,
  options: Options
) => {
  const steps = linkToolCalls(parseTrajectorySteps(outputs), llmSpans, toolSpans);
  const { rawSpans, spanTypes } = planTrajectoryPreviews(steps, llmSpans, toolSpans);
  const rendered =
    rawSpans.length > 0
      ? await resolvePreviews(
          rawSpans,
          rawSpans.map((s) => s.spanId),
          spanTypes,
          projectId,
          { skipGeneration: options.skipGeneration }
        )
      : {};
  return { steps, rendered };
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
  const rows = await executeQuery<{ span_id: string; position: number; message: string }>(
    { query: OUTPUTS_QUERY, parameters: { traceId }, projectId },
    { actor: options.actor }
  );
  const outputs = rows.map((r) => ({ spanId: r.span_id, position: Number(r.position), message: r.message }));
  const { steps, rendered } = await renderSteps(outputs, llmSpans, toolSpans, projectId, options);
  return assembleTranscriptTrajectory(steps, rendered);
};

export const GetTrajectoryPreviewsSchema = z.object({
  projectId: z.guid(),
  traceId: z.guid(),
  steps: z
    .array(
      z.object({
        spanId: z.string(),
        name: z.string(),
        text: z.boolean(),
        calls: z.array(z.object({ key: z.string(), index: z.number().int().min(0), name: z.string() })),
      })
    )
    .max(500),
});

const REQUESTED_OUTPUTS_QUERY = `
  SELECT span_id, position, message
  FROM trajectory_messages
  WHERE trace_id = {traceId: UUID} AND is_output AND role = 'assistant' AND span_id IN {spanIds: Array(UUID)}
  ORDER BY message_index
`;

/**
 * The trajectory view's rendered text for the steps on screen (`trajectoryPreviews`). The client names what it wants
 * by the items' keys, so only those outputs are read and nothing is linked again.
 */
export const getTrajectoryPreviews = async (
  input: z.infer<typeof GetTrajectoryPreviewsSchema>,
  options: Options = {}
): Promise<{ previews: Record<string, string> }> => {
  const { projectId, traceId, steps: requests } = GetTrajectoryPreviewsSchema.parse(input);
  if (requests.length === 0) return { previews: {} };
  const rows = await executeQuery<{ span_id: string; position: number; message: string }>(
    {
      query: REQUESTED_OUTPUTS_QUERY,
      parameters: { traceId, spanIds: [...new Set(requests.map((r) => r.spanId))] },
      projectId,
    },
    { actor: options.actor }
  );
  const steps = parseTrajectorySteps(
    rows.map((r) => ({ spanId: r.span_id, position: Number(r.position), message: r.message }))
  );
  const { rawSpans, spanTypes } = planRequestedPreviews(steps, requests);
  const rendered =
    rawSpans.length > 0
      ? await resolvePreviews(
          rawSpans,
          rawSpans.map((s) => s.spanId),
          spanTypes,
          projectId,
          { skipGeneration: options.skipGeneration }
        )
      : {};
  return { previews: trajectoryPreviews(steps, requests, rendered) };
};

// Bigger messages (a huge file read, an inline image) are not read: the view shows a clipped preview anyway.
const MAX_MESSAGE_BYTES = 1024 * 1024;

// Everything but system prompts and tool definitions; `other` covers inputs only their content can classify. The view
// drops this trace's outputs where they are resent, so an assistant turn still in a span's input predates the trace
// (a chat session's earlier turns): that input is kept only after it, unless it is the last input (a prefill). Tool
// results are only returned to the window, which needs them so the turn before a span's trailing results is not taken
// for a prefill; the view shows calls without results.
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

interface MessageRow {
  message_index: number;
  span_id: string;
  output: number;
  position: number;
  role: string;
  content: string;
}

/**
 * The trajectory view's rows: the trace's conversation, with each LLM call's output as raw text and its calls without
 * arguments. Rendering waits on the preview pipeline (sometimes an LLM call), so the client loads that text for the
 * rows on screen through `getTrajectoryPreviews`.
 */
export const getTrajectoryView = async (
  input: z.infer<typeof GetTranscriptTrajectorySchema>,
  options: { actor?: SqlActor } = {}
): Promise<TrajectoryView> => {
  const { projectId, traceId, llmSpans, toolSpans } = GetTranscriptTrajectorySchema.parse(input);
  const rows = await executeQuery<MessageRow>(
    { query: MESSAGES_QUERY, parameters: { traceId }, projectId },
    { actor: options.actor }
  );
  const messages = rows.map((r) => ({
    messageIndex: Number(r.message_index),
    spanId: r.span_id,
    isOutput: Number(r.output) === 1,
    position: Number(r.position),
    role: r.role,
    message: r.content,
  }));
  const outputs = rows.flatMap((r) =>
    Number(r.output) === 1 && r.content !== ""
      ? [{ spanId: r.span_id, position: Number(r.position), message: r.content }]
      : []
  );
  return { items: buildTrajectoryItems(messages, linkToolCalls(parseTrajectorySteps(outputs), llmSpans, toolSpans)) };
};
