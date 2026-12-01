import assert from "node:assert/strict";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import { test } from "node:test";

// Path params are what the route authorizes, so handlers spread the request body before them:
// `{ ...body, projectId }`, never `{ projectId, ...body }`, where a body field would win.
const API_ROOT = join(__dirname, "../app/api");
// Innermost object literals; destructuring patterns (`{ a, ...rest } =`) are skipped below.
const OBJECT_LITERAL = /\{([^{}]*)\}(?!\s*=[^=>])/g;

const routeFiles = (dir: string): string[] =>
  readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    if (statSync(path).isDirectory()) return routeFiles(path);
    return name === "route.ts" ? [path] : [];
  });

const pathParams = (file: string): string[] =>
  [...relative(API_ROOT, file).matchAll(/\[(?:\.\.\.)?(\w+)\]/g)].map(([, name]) => name);

test("path params are applied after any spread in route handlers", () => {
  const overridable: string[] = [];
  for (const file of routeFiles(API_ROOT)) {
    const params = pathParams(file);
    if (params.length === 0) continue;
    const source = readFileSync(file, "utf8");
    for (const [literal, inner] of source.matchAll(OBJECT_LITERAL)) {
      const lastSpread = inner.lastIndexOf("...");
      if (lastSpread === -1) continue;
      const beforeSpread = inner.slice(0, lastSpread);
      for (const param of params) {
        if (new RegExp(`(^|[\\s,])${param}\\s*[,:]`).test(beforeSpread)) {
          overridable.push(`${relative(API_ROOT, file)}: ${literal.replace(/\s+/g, " ")}`);
          break;
        }
      }
    }
  }
  assert.deepEqual(overridable, [], "move the path params after the spread: `{ ...body, projectId }`");
});
