import { createGoogleGenerativeAI } from "@ai-sdk/google";
import { observe } from "@lmnr-ai/lmnr";
import { experimental_decide } from "ai";
import { chunk, isPlainObject, isString, mapValues } from "lodash";

import { DESCRIPTIVE_KEYS } from "./heuristic";
import { isDictionaryLike, isOpaqueString, METADATA_KEYS } from "./utils";

export type PreviewVariant = "generic" | "llm_tool_only";

const DECISION_MODEL = "gemini-decision-2";
// Decisions API limits: 2-255 options per choice question, option ids up to 128 chars, 1,000 questions per request.
const MAX_OPTIONS = 255;
const MAX_OPTION_CHARS = 128;
const MAX_QUESTIONS = 1000;
const SAMPLE_CHARS = 80;
// Mustache splits names on "." and stops at whitespace and braces.
const MUSTACHE_NAME = /^[\w-]+$/;
// A tool's arguments are a struct whatever their keys look like; only other nested maps can be dictionaries.
const ARGUMENT_KEYS: ReadonlySet<string> = new Set([
  "input",
  "arguments",
  "args",
  "params",
  "parameters",
  "action_input",
  "body",
]);
// Like metadata, nothing under provider bookkeeping is a preview.
const SKIPPED_KEYS: ReadonlySet<string> = new Set([
  ...METADATA_KEYS,
  "providerOptions",
  "providerMetadata",
  "service_tier",
]);
// A serialized null (Python's `None`) reads as text but says nothing.
const NULL_TEXT = /^(none|null|undefined|nan)$/i;

const DECISION_INPUT =
  "Laminar previews each step of an AI agent's trace in one line. Each question lists the fields of one step's " +
  "payload, usually a tool call's arguments, as options: the field's path, then a sample value.";

const instructions = (name?: string) =>
  `Which field's value best tells a person skimming the trace what ${name ? `the "${name}" step` : "this step"} ` +
  "does? Prefer a human-readable description, or else the step's main argument (a query, file path, URL, command " +
  "or message), over names, IDs, flags and numbers.";

const lastKey = (path: string) => path.slice(path.lastIndexOf(".") + 1);

export interface PreviewStructure {
  data: unknown;
  variant?: PreviewVariant;
  name?: string;
}

export interface PreviewCandidate {
  path: string;
  sample: string;
}

/** A structure's template; `confidence` is the model's, null when code decided. */
export interface PreviewDecision {
  template: string | null;
  confidence: number | null;
}

/**
 * Text leaves a Mustache path renders on every payload of this shape, arrays read through their first item. Numbers
 * and flags never make a preview, and a choice question has no "none": a shape without text goes to the heuristic.
 * Metadata and provider bookkeeping (whole subtrees), nested dictionary-like maps, serialized nulls and opaque values
 * are left out.
 */
export const previewCandidates = (data: unknown): PreviewCandidate[] => {
  const out: PreviewCandidate[] = [];
  const walk = (value: unknown, path: string) => {
    if (isString(value)) {
      const sample = value.replace(/\s+/g, " ").trim();
      if (path && sample && !NULL_TEXT.test(sample) && !isOpaqueString(sample)) {
        out.push({ path, sample: sample.slice(0, SAMPLE_CHARS) });
      }
      return;
    }
    if (Array.isArray(value)) {
      walk(value[0], `${path}.0`);
      return;
    }
    if (!isPlainObject(value)) return;
    const obj = value as Record<string, unknown>;
    if (path !== "" && !ARGUMENT_KEYS.has(lastKey(path)) && isDictionaryLike(obj)) return;
    for (const [key, child] of Object.entries(obj)) {
      if (MUSTACHE_NAME.test(key) && !SKIPPED_KEYS.has(key)) walk(child, path ? `${path}.${key}` : key);
    }
  };
  walk(Array.isArray(data) ? data[0] : data, "");
  return out.filter((c) => c.path.length <= MAX_OPTION_CHARS).slice(0, MAX_OPTIONS);
};

// Tool-only previews keep to the descriptive allowlist, and a lone field needs no choice; anything else is asked.
const decideInCode = (candidates: PreviewCandidate[], variant?: PreviewVariant): PreviewCandidate | null | "ask" => {
  if (variant === "llm_tool_only") {
    for (const key of DESCRIPTIVE_KEYS) {
      const hit = candidates.find((c) => lastKey(c.path) === key);
      if (hit) return hit;
    }
    return null;
  }
  if (candidates.length <= 1) return candidates[0] ?? null;
  return "ask";
};

interface ChoiceQuestion {
  type: "choice";
  instructions: string;
  criteria: Record<string, string>;
}

const askDecisions = async (questions: Record<string, ChoiceQuestion>, apiKey: string) => {
  const { answers, providerMetadata } = await experimental_decide({
    model: createGoogleGenerativeAI({ apiKey }).decisionModel(DECISION_MODEL),
    state: DECISION_INPUT,
    questions,
    maxRetries: 0,
    abortSignal: AbortSignal.timeout(5000),
  });
  const confidence = (providerMetadata?.google?.confidence ?? {}) as Record<string, number | undefined>;
  return mapValues(answers, (answer, id) => ({ choice: answer.choice, confidence: confidence[id] }));
};

/** One preview template per structure: code decides the obvious ones, Gemini Decision picks among the rest's fields. */
export const decidePreviewKeys = async (structures: PreviewStructure[], apiKey: string): Promise<PreviewDecision[]> =>
  observe({ name: "previews:decide-preview-keys", input: { count: structures.length } }, async () => {
    const picked: Array<{ path: string | null; confidence: number | null }> = [];
    const asked: Array<{ index: number; candidates: PreviewCandidate[] }> = [];

    structures.forEach((s, index) => {
      const candidates = previewCandidates(s.data);
      const decided = decideInCode(candidates, s.variant);
      if (decided === "ask") asked.push({ index, candidates });
      picked[index] = { path: decided === "ask" ? null : (decided?.path ?? null), confidence: null };
    });

    let error: string | null = null;
    try {
      for (const batch of chunk(asked, MAX_QUESTIONS)) {
        const questions = Object.fromEntries(
          batch.map(({ index, candidates }) => [
            `s${index}`,
            {
              type: "choice" as const,
              instructions: instructions(structures[index].name),
              criteria: Object.fromEntries(candidates.map((c) => [c.path, c.sample])),
            },
          ])
        );
        const answers = await askDecisions(questions, apiKey);
        for (const { index, candidates } of batch) {
          const answer = answers[`s${index}`];
          if (answer?.choice && candidates.some((c) => c.path === answer.choice)) {
            picked[index] = { path: answer.choice, confidence: answer.confidence ?? null };
          }
        }
      }
    } catch (e) {
      error = e instanceof Error ? e.message : String(e);
    }

    // A root array renders the field of each item.
    const decisions = picked.map(({ path, confidence }, i): PreviewDecision => ({
      template: path && (Array.isArray(structures[i].data) ? `{{#.}}{{{${path}}}}{{/.}}` : `{{{${path}}}}`),
      confidence,
    }));
    return { decisions, asked: asked.length, error };
  }).then((r) => r.decisions);
