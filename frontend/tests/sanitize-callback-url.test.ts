import assert from "node:assert/strict";
import { test } from "node:test";

import { sanitizeCallbackUrl } from "@/lib/utils";

test("same-origin paths are kept", () => {
  assert.equal(sanitizeCallbackUrl("/project/1/traces?a=b#c"), "/project/1/traces?a=b#c");
  assert.equal(sanitizeCallbackUrl("/a/../b"), "/b");
});

test("paths that are not same-origin fall back to the default", () => {
  for (const raw of [
    "https://example.com",
    "//example.com",
    "/\\example.com",
    "/.//example.com",
    "/..//example.com",
    "/%2e//example.com",
    "/a/..//example.com",
    "/.\\/example.com",
  ]) {
    assert.equal(sanitizeCallbackUrl(raw, "/default"), "/default", raw);
  }
});
