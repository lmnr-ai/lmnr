import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { linkToolCalls, outputRowsOf, parseTrajectorySteps } from "@/lib/traces/trajectory";
import { buildTrajectoryItems } from "@/lib/traces/trajectory-view";

// The same turn in every message format: a question about a picture, answered with thinking, text and one tool call.
// Whatever recorded it, the trajectory shows the same rows. A new format, or a new shape of one, goes here.
const QUESTION = "What is in this picture?";
const THINKING = "I should look it up.";
const ANSWER = "Looking it up.";
const ARGS = { q: "cat", limit: 3 };
const PIXEL = "iVBORw0KGgo=";
const DATA_URL = `data:image/png;base64,${PIXEL}`;

const user = (...content: object[]) => ({ role: "user", content });
const assistant = (...content: object[]) => ({ role: "assistant", content });
const question = { type: "text", text: QUESTION };
const answer = { type: "text", text: ANSWER };

const openaiCall = { id: "c1", type: "function", function: { name: "lookup", arguments: JSON.stringify(ARGS) } };
const openaiQuestion = user(question, { type: "image_url", image_url: { url: DATA_URL } });
const openaiAnswer = { role: "assistant", content: ANSWER, tool_calls: [openaiCall] };
const responsesQuestion = user({ type: "input_text", text: QUESTION }, { type: "input_image", image_url: DATA_URL });
const responsesItems = [
  { type: "reasoning", id: "rs_1", summary: [{ type: "summary_text", text: THINKING }] },
  { type: "message", ...assistant({ type: "output_text", text: ANSWER, annotations: [] }) },
  { type: "function_call", call_id: "c1", name: "lookup", arguments: JSON.stringify(ARGS) },
];
const geminiQuestion = {
  role: "user",
  parts: [{ text: QUESTION }, { inlineData: { mimeType: "image/png", data: PIXEL } }],
};
const geminiAnswer = {
  role: "model",
  parts: [{ text: THINKING, thought: true }, { text: ANSWER }, { functionCall: { name: "lookup", args: ARGS } }],
};

const FORMATS: Record<string, [question: unknown, output: object[]]> = {
  "Anthropic messages": [
    user({ type: "image", source: { type: "base64", media_type: "image/png", data: PIXEL } }, question),
    [
      assistant({ type: "thinking", thinking: THINKING, signature: "s" }, answer, {
        type: "tool_use",
        id: "c1",
        name: "lookup",
        input: ARGS,
      }),
    ],
  ],
  "OpenAI chat message": [openaiQuestion, [openaiAnswer]],
  "OpenAI chat choices": [openaiQuestion, [{ index: 0, finish_reason: "tool_calls", message: openaiAnswer }]],
  "LiteLLM (OpenAI with reasoning_content)": [openaiQuestion, [{ ...openaiAnswer, reasoning_content: THINKING }]],
  "OpenAI Responses items": [responsesQuestion, responsesItems],
  "OpenAI Responses object (Agents SDK)": [
    responsesQuestion,
    [{ id: "resp_1", object: "response", model: "gpt-4o-mini", output: responsesItems }],
  ],
  "OTel GenAI parts": [
    {
      role: "user",
      parts: [
        { type: "text", content: QUESTION },
        { type: "blob", mime_type: "image/png", modality: "image", content: PIXEL },
      ],
    },
    [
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
  ],
  "Vercel AI SDK": [
    user(question, { type: "file", data: DATA_URL, mediaType: "image/png" }),
    [
      assistant({ type: "reasoning", text: THINKING }, answer, {
        type: "tool-call",
        toolCallId: "c1",
        toolName: "lookup",
        input: ARGS,
      }),
    ],
  ],
  "OpenCode V2": [
    user(question, { type: "media", media: { source: { type: "base64", data: PIXEL, mediaType: "image/png" } } }),
    [
      assistant({ type: "reasoning", text: THINKING }, answer, {
        type: "tool-call",
        id: "c1",
        name: "lookup",
        input: ARGS,
      }),
    ],
  ],
  "LangChain (also our Claude Code plugin before 0.2.1)": [
    { role: "user", content: QUESTION },
    [{ ...openaiAnswer, tool_calls: [{ id: "c1", name: "lookup", arguments: ARGS }] }],
  ],
  "Gemini content": [geminiQuestion, [geminiAnswer]],
  "Gemini candidates": [geminiQuestion, [{ content: geminiAnswer, finish_reason: "STOP", index: 0 }]],
};
// These have no place for thinking.
const NO_THINKING = /^OpenAI chat|^LangChain/;

describe("the trajectory shows every message format the same", () => {
  for (const [name, [input, output]] of Object.entries(FORMATS)) {
    it(name, () => {
      const outputs = outputRowsOf("a", JSON.stringify(output));
      const steps = linkToolCalls(
        parseTrajectorySteps(outputs),
        [{ spanId: "a", name: "llm", startTime: 0 }],
        [{ spanId: "tool", name: "any name", startTime: 1, input: ARGS }]
      );
      const rows = [
        { spanId: "a", position: 0, message: JSON.stringify(input), isOutput: false, role: "user" },
        ...outputs.map((row) => ({ ...row, isOutput: true, role: "assistant" })),
      ].map((row, messageIndex) => ({ ...row, messageIndex }));
      const items = buildTrajectoryItems(rows, steps).map((item) => {
        if (item.kind === "tool") return [item.name, item.input, item.spanId];
        return item.kind === "user" ? [item.text] : [item.reasoning, item.text];
      });
      const thinking = NO_THINKING.test(name) ? null : THINKING;
      assert.deepEqual(items, [[QUESTION], [thinking, ANSWER], ["lookup", "q: cat, limit: 3", "tool"]]);
    });
  }
});
