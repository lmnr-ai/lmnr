import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { test } from "node:test";

// Render templates run user-written JSX. `allow-scripts` together with `allow-same-origin`
// would run that code on the app origin, as whoever views the template (stored XSS).
const RENDERER = join(__dirname, "../components/ui/template-renderer/jsx-renderer.tsx");

test("template renderer iframe gets an opaque origin", () => {
  const source = readFileSync(RENDERER, "utf8");
  const sandboxes = [...source.matchAll(/sandbox="([^"]*)"/g)].map(([, value]) => value);
  assert.deepEqual(sandboxes, ["allow-scripts"]);
  assert.doesNotMatch(source, /contentDocument/, "the frame is cross-origin; talk to it through postMessage");
});

// A template can navigate its own frame to any frame-src host and keep receiving the viewer's data there,
// so no listed host may serve user-uploaded pages (unpkg, jsdelivr and esm.sh serve any npm package's files).
test("CSP frame-src lists no host that serves user-uploaded pages", () => {
  const config = readFileSync(join(__dirname, "../next.config.ts"), "utf8");
  assert.equal(config.match(/frame-src ([^;]*);/)?.[1], "'self' https://www.youtube-nocookie.com");
});
