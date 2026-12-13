import { makeSignature } from "better-auth/crypto";
import { toNextJsHandler } from "better-auth/next-js";
import { eq } from "drizzle-orm";
import { type NextRequest, NextResponse } from "next/server";

import { handlerNoAudit } from "@/lib/audit";
import { auth } from "@/lib/auth";
import { db } from "@/lib/db/drizzle";
import { deviceCodes } from "@/lib/db/migrations/schema";

const handlers = toNextJsHandler(auth);

// IdP-registered NextAuth callbacks whose Better Auth handler lives at another path. Not a
// next.config rewrite: route handlers get the pre-rewrite URL, which Better Auth routes on.
const LEGACY_CALLBACKS: [from: string, to: string][] = [
  ["/api/auth/callback/okta", "/api/auth/sso/callback"],
  ["/api/auth/callback/azure-ad", "/api/auth/callback/microsoft-entra-id"],
];

const remapLegacyCallback = (req: NextRequest): Request => {
  const url = new URL(req.url);
  const legacy = LEGACY_CALLBACKS.find(([from]) => url.pathname.endsWith(from));
  if (!legacy) return req;
  url.pathname = url.pathname.slice(0, -legacy[0].length) + legacy[1];
  return new Request(url, req);
};

export const GET = (req: NextRequest) => handlers.GET(remapLegacyCallback(req));
// SCIM provisioning (/api/auth/scim/v2/*) replaces and patches Users and Groups.
export const PUT = handlerNoAudit("Better Auth endpoints; sign-ins are out of scope for v1", handlers.PUT);
export const PATCH = handlerNoAudit("Better Auth endpoints; sign-ins are out of scope for v1", handlers.PATCH);
export const DELETE = handlerNoAudit("Better Auth endpoints; sign-ins are out of scope for v1", handlers.DELETE);

// The bearer plugin requires `<token>.<hmac>` (requireSignature), the same value a
// session cookie carries; build it the way the plugin signs unsigned tokens.
const signSessionToken = async (token: string): Promise<string> =>
  `${token}.${await makeSignature(token, (await auth.$context).secret)}`;

// CLI device flow. BetterAuth's /device/token returns the raw session token as
// `access_token`, which the bearer plugin rejects, so the response carries the
// signed form instead. It also DELETES the device row before responding, and a
// before-hook's setHeader does not survive to the response. So we read the row's
// `metadata` here — before BetterAuth deletes it — and attach it to the response
// as the x-lmnr-metadata header for the polling CLI. `scope` stays the real OAuth
// scope; no projectId smuggling.
export const POST = handlerNoAudit(
  "Better Auth endpoints; sign-ins are out of scope for v1",
  async (req: NextRequest): Promise<Response> => {
    if (!req.nextUrl.pathname.endsWith("/device/token")) {
      return handlers.POST(req);
    }

    let metadata: string | null = null;
    try {
      const body = (await req.clone().json()) as { device_code?: string };
      if (body?.device_code) {
        const [row] = await db
          .select({ metadata: deviceCodes.metadata })
          .from(deviceCodes)
          .where(eq(deviceCodes.deviceCode, body.device_code))
          .limit(1);
        // Capture metadata whenever present — do NOT gate on status here. Approve
        // writes metadata WHILE the row is still pending, then flips status. If we
        // required "approved" and this read saw "pending" but BetterAuth's own
        // (slightly later) read in the same request saw "approved", it would issue
        // the token AND delete the row — dropping the header with no way to recover
        // it on a retry. The real gate is `res.ok` below: emit only once a token
        // was actually issued (which means approved).
        metadata = row?.metadata ?? null;
      }
    } catch {
      // Best-effort — never block token issuance on the metadata lookup.
    }

    const res = await handlers.POST(req);
    // Errors (authorization_pending, slow_down, ...) carry no token; pass them through.
    if (!res.ok) {
      return res;
    }

    const body = (await res.json()) as { access_token?: string };
    if (body.access_token) {
      body.access_token = await signSessionToken(body.access_token);
    }
    const headers = new Headers(res.headers);
    headers.delete("content-length");
    if (metadata) {
      headers.set("x-lmnr-metadata", metadata);
    }
    return NextResponse.json(body, { status: res.status, statusText: res.statusText, headers });
  }
);
