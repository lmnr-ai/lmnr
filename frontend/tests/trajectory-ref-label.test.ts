import assert from "node:assert/strict";
import { describe, it } from "node:test";

import { trajectoryRefLabel } from "@/lib/traces/trajectory-ref";

describe("trajectoryRefLabel", () => {
  it("names the cited part of a step", () => {
    assert.equal(trajectoryRefLabel("d1914a/5/message"), "Step 5 · message");
    assert.equal(trajectoryRefLabel("d1914a/5/tool"), "Step 5 · tool calls");
    assert.equal(trajectoryRefLabel("d1914a/5/observation"), "Step 5 · tool result");
    assert.equal(trajectoryRefLabel("d1914a/4"), "Step 4");
  });

  it("names actions, their results and their arguments", () => {
    assert.equal(trajectoryRefLabel("d1914a/5/1"), "Step 5 · tool call");
    assert.equal(trajectoryRefLabel("d1914a/5/1/observation"), "Step 5 · tool result");
    assert.equal(trajectoryRefLabel("d1914a/5/1/command"), "Step 5 · tool call");
  });

  it("uses the span name when the span is known", () => {
    assert.equal(trajectoryRefLabel("d1914a/5/reasoning", "openai.chat"), "openai.chat · reasoning");
    assert.equal(trajectoryRefLabel("d1914a-2/3", "anthropic.chat"), "anthropic.chat");
  });

  it("labels a system prompt", () => {
    assert.equal(trajectoryRefLabel("d1914a/system", "openai.chat"), "System prompt");
  });

  it("leaves other labels alone", () => {
    assert.equal(trajectoryRefLabel("openai.chat"), null);
    assert.equal(trajectoryRefLabel("span a1b2c3"), null);
    assert.equal(trajectoryRefLabel("see d1914a/5/message"), null);
  });
});
