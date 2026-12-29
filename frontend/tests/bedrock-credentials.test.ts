import assert from "node:assert/strict";
import { afterEach, beforeEach, describe, it } from "node:test";

import { isAiProviderConfigured } from "@/lib/ai/model";

const VARS = [
  "LLM_PROVIDER",
  "LLM_SYSTEM_WORKSPACE_ID",
  "LLM_DEFAULT_HEADERS_JSON",
  "AWS_ACCESS_KEY_ID",
  "AWS_SECRET_ACCESS_KEY",
  "AWS_BEARER_TOKEN_BEDROCK",
  "AWS_REGION",
];

describe("LLM_PROVIDER=bedrock credentials", () => {
  const saved = Object.fromEntries(VARS.map((name) => [name, process.env[name]]));
  const restore = () => {
    for (const name of VARS) {
      if (saved[name] === undefined) delete process.env[name];
      else process.env[name] = saved[name];
    }
  };

  beforeEach(() => {
    for (const name of VARS) delete process.env[name];
    process.env.LLM_PROVIDER = "bedrock";
  });
  afterEach(restore);

  const keys = { AWS_ACCESS_KEY_ID: "key", AWS_SECRET_ACCESS_KEY: "secret" };
  const region = { AWS_REGION: "us-east-1" };

  for (const { name, env, expected } of [
    { name: "keys", env: { ...keys, ...region }, expected: true },
    { name: "keys with a blank API key", env: { ...keys, ...region, AWS_BEARER_TOKEN_BEDROCK: "" }, expected: true },
    { name: "API key", env: { ...region, AWS_BEARER_TOKEN_BEDROCK: "token" }, expected: true },
    { name: "no region", env: { ...keys, AWS_BEARER_TOKEN_BEDROCK: "token" }, expected: false },
    { name: "region only", env: region, expected: false },
  ]) {
    it(`${name}: ${expected ? "configured" : "not configured"}`, () => {
      Object.assign(process.env, env);
      assert.strictEqual(isAiProviderConfigured(), expected);
    });
  }
});
