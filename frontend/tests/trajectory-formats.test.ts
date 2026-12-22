import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { linkToolCalls, outputRowsOf, parseTrajectorySteps } from "@/lib/traces/trajectory";
import { buildTrajectoryItems, type TrajectoryMessageRow } from "@/lib/traces/trajectory-view";

// The same turn in every message format: a question about a picture, answered with thinking, text and one tool call.
// Whatever recorded it, the trajectory shows the same rows. A new format, or a new shape of one, goes here.
const QUESTION = "What is in this picture?";
const THINKING = "I should look it up.";
const ANSWER = "Looking it up.";
const ARGS = { q: "cat", limit: 3 };
const JSON_ARGS = JSON.stringify(ARGS);
const PIXEL = "iVBORw0KGgo=";
const DATA_URL = `data:image/png;base64,${PIXEL}`;

const openaiQuestion = {
  role: "user",
  content: [
    { type: "text", text: QUESTION },
    { type: "image_url", image_url: { url: DATA_URL } },
  ],
};
const openaiCall = { id: "c1", type: "function", function: { name: "lookup", arguments: JSON_ARGS } };
const responsesQuestion = {
  role: "user",
  content: [
    { type: "input_text", text: QUESTION },
    { type: "input_image", image_url: DATA_URL, detail: "auto" },
  ],
};
const responsesItems = [
  { type: "reasoning", id: "rs_1", summary: [{ type: "summary_text", text: THINKING }] },
  {
    type: "message",
    id: "msg_1",
    role: "assistant",
    status: "completed",
    content: [{ type: "output_text", text: ANSWER, annotations: [] }],
  },
  { type: "function_call", id: "fc_1", call_id: "c1", name: "lookup", arguments: JSON_ARGS, status: "completed" },
];
const geminiAnswer = {
  role: "model",
  parts: [{ text: THINKING, thought: true }, { text: ANSWER }, { functionCall: { name: "lookup", args: ARGS } }],
};
const geminiQuestion = {
  role: "user",
  parts: [{ text: QUESTION }, { inlineData: { mimeType: "image/png", data: PIXEL } }],
};

interface Format {
  question: unknown;
  output: unknown;
  /** The format has no place for thinking. */
  noThinking?: boolean;
}

const FORMATS: Record<string, Format> = {
  "Anthropic messages": {
    question: {
      role: "user",
      content: [
        { type: "image", source: { type: "base64", media_type: "image/png", data: PIXEL } },
        { type: "text", text: QUESTION },
      ],
    },
    output: [
      {
        role: "assistant",
        content: [
          { type: "thinking", thinking: THINKING, signature: "s" },
          { type: "text", text: ANSWER },
          { type: "tool_use", id: "c1", name: "lookup", input: ARGS },
        ],
      },
    ],
  },
  "OpenAI chat message": {
    question: openaiQuestion,
    output: [{ role: "assistant", content: ANSWER, tool_calls: [openaiCall] }],
    noThinking: true,
  },
  "OpenAI chat choices": {
    question: openaiQuestion,
    output: [
      {
        index: 0,
        finish_reason: "tool_calls",
        message: { role: "assistant", content: ANSWER, tool_calls: [openaiCall] },
      },
    ],
    noThinking: true,
  },
  "LiteLLM (OpenAI with reasoning_content)": {
    question: openaiQuestion,
    output: [{ role: "assistant", content: ANSWER, reasoning_content: THINKING, tool_calls: [openaiCall] }],
  },
  "OpenAI Responses items": { question: responsesQuestion, output: responsesItems },
  "OpenAI Responses object (Agents SDK)": {
    question: responsesQuestion,
    output: [{ id: "resp_1", object: "response", model: "gpt-4o-mini", output: responsesItems }],
  },
  "OTel GenAI parts": {
    question: {
      role: "user",
      parts: [
        { type: "text", content: QUESTION },
        { type: "blob", mime_type: "image/png", modality: "image", content: PIXEL },
      ],
    },
    output: [
      {
        role: "assistant",
        finish_reason: "tool_call",
        parts: [
          { type: "thinking", content: THINKING },
          { type: "text", content: ANSWER },
          { type: "tool_call", id: "c1", name: "lookup", arguments: ARGS },
        ],
      },
    ],
  },
  "Vercel AI SDK": {
    question: {
      role: "user",
      content: [
        { type: "text", text: QUESTION },
        { type: "file", data: DATA_URL, mediaType: "image/png" },
      ],
    },
    output: [
      {
        role: "assistant",
        content: [
          { type: "reasoning", text: THINKING },
          { type: "text", text: ANSWER },
          { type: "tool-call", toolCallId: "c1", toolName: "lookup", input: ARGS },
        ],
      },
    ],
  },
  "OpenCode V2": {
    question: {
      role: "user",
      content: [
        { type: "text", text: QUESTION },
        { type: "media", media: { source: { type: "base64", data: PIXEL, mediaType: "image/png" } } },
      ],
    },
    output: [
      {
        role: "assistant",
        content: [
          { type: "reasoning", text: THINKING },
          { type: "text", text: ANSWER },
          { type: "tool-call", id: "c1", name: "lookup", input: ARGS },
        ],
      },
    ],
  },
  "LangChain (also our Claude Code plugin before 0.2.1)": {
    question: { role: "user", content: QUESTION },
    output: [{ role: "assistant", content: ANSWER, tool_calls: [{ id: "c1", name: "lookup", arguments: ARGS }] }],
    noThinking: true,
  },
  "Gemini content": { question: geminiQuestion, output: [geminiAnswer] },
  "Gemini candidates": {
    question: geminiQuestion,
    output: [{ content: geminiAnswer, finish_reason: "STOP", index: 0 }],
  },
};

/** A trace of one LLM call, as the view reads it: its question and its output, one row per message. */
const rowsOf = ({ question, output }: Format) => {
  const input: TrajectoryMessageRow = {
    messageIndex: 0,
    spanId: "a",
    isOutput: false,
    position: 0,
    role: "user",
    message: JSON.stringify(question),
  };
  const outputs = outputRowsOf("a", JSON.stringify(output)).map((row, i) => ({
    ...row,
    messageIndex: i + 1,
    isOutput: true,
    role: "assistant",
  }));
  return [input, ...outputs];
};

describe("the trajectory shows every message format the same", () => {
  for (const [name, format] of Object.entries(FORMATS)) {
    it(name, () => {
      const rows = rowsOf(format);
      const steps = linkToolCalls(
        parseTrajectorySteps(rows.filter((row) => row.isOutput)),
        [{ spanId: "a", name: "llm", startTime: 0 }],
        [{ spanId: "tool", name: "any name", startTime: 1, input: ARGS }]
      );
      const items = buildTrajectoryItems(rows, steps).map((item) => {
        if (item.kind === "user") return ["user", item.text];
        if (item.kind === "llm") return ["llm", item.reasoning, item.text];
        return ["tool", item.name, item.input, item.spanId];
      });
      assert.deepStrictEqual(items, [
        ["user", QUESTION],
        ["llm", format.noThinking ? null : THINKING, ANSWER],
        ["tool", "lookup", "q: cat, limit: 3", "tool"],
      ]);
    });
  }
});
