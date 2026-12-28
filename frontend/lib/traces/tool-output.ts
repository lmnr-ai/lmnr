import { processMessages } from "@/lib/spans/process-messages";
import { normalizeSpanPayload } from "@/lib/spans/turn";
import { normalizeMessage } from "@/lib/spans/turn-parts";
import { tryParse } from "@/lib/traces/trajectory";

const isTextPart = (part: unknown): part is { type: "text"; text: string } =>
  typeof part === "object" &&
  part !== null &&
  "type" in part &&
  part.type === "text" &&
  "text" in part &&
  typeof part.text === "string";

const BASE64 = /^(data:[^,]*,)?[A-Za-z0-9+/_=-]{1000,}$/;

/** A tool's output as text: text parts read as one string, and encoded files (a screenshot) shrink to their size. */
export const toolOutputText = (output: unknown): string | null => {
  if (output === null || output === undefined) return null;
  if (typeof output === "string") return output;
  if (Array.isArray(output) && output.every(isTextPart)) return output.map((part) => part.text).join("\n");
  return JSON.stringify(
    output,
    (_key, value) => (typeof value === "string" && BASE64.test(value) ? `<${value.length} base64 characters>` : value),
    2
  );
};

/** The result of the call `callId` among messages an LLM call received, as text; null when none holds it. */
export const findCallResult = (messages: string[], callId: string): string | null => {
  for (const message of messages) {
    const parsed = processMessages([normalizeSpanPayload(tryParse(message))]);
    for (let i = 0; i < parsed.messages.length; i++) {
      for (const part of normalizeMessage(parsed, i)?.parts ?? []) {
        if (part.kind === "tool-result" && part.id === callId) return toolOutputText(part.output);
      }
    }
  }
  return null;
};
