import assert from "node:assert/strict";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import { test } from "node:test";

// Next renders layouts and pages separately, so every page and nested layout that loads data checks access itself.
const PROJECT_ROOT = join(__dirname, "../app/(auth)/(app)/project/[projectId]");
const LOADS_DATA = /from "@\/lib\/(?:actions\/|db\/|clickhouse\/)/;
// Type and constant modules under lib/actions load nothing.
const TYPES_ONLY = /^import .*from "@\/lib\/actions\/[^"]*(?:types|schema)";$/gm;

const serverEntries = (dir: string): string[] =>
  readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return serverEntries(path);
    return name === "page.tsx" || name === "layout.tsx" ? [path] : [];
  });

test("project pages and layouts that load data check project access", () => {
  const files = serverEntries(PROJECT_ROOT);
  assert.ok(files.length > 20, "found the project pages");
  const unchecked = files.filter((file) => {
    const source = readFileSync(file, "utf8").replace(TYPES_ONLY, "");
    return LOADS_DATA.test(source) && !source.includes("await requireProjectAccess(");
  });
  assert.deepEqual(
    unchecked.map((file) => relative(PROJECT_ROOT, file)),
    [],
    "call `await requireProjectAccess(projectId)` before loading anything"
  );
});
