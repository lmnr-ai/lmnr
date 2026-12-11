import { randomUUID } from "crypto";

import { mcp } from "@better-auth/mcp";
import { betterAuth, type BetterAuthOptions } from "better-auth";
import { drizzleAdapter } from "better-auth/adapters/drizzle";
import { nextCookies } from "better-auth/next-js";
import { bearer } from "better-auth/plugins/bearer";
import { deviceAuthorization } from "better-auth/plugins/device-authorization";
import { genericOAuth, keycloak, microsoftEntraId } from "better-auth/plugins/generic-oauth";
import { jwt } from "better-auth/plugins/jwt";
import { eq, sql } from "drizzle-orm";

import { postAuditEvent } from "@/lib/audit/post";
import { authDb } from "@/lib/auth-db";
import { localEmail } from "@/lib/auth-local-email";
import { OKTA_PROVIDER_ID } from "@/lib/auth-okta/constants";
import { oktaSCIM } from "@/lib/auth-okta/scim";
import { oktaIssuerOrigin, oktaSSO } from "@/lib/auth-okta/sso";
import { invalidateMemberAccessCache } from "@/lib/authorization/member-cache";
import { db } from "@/lib/db/drizzle";
import * as schema from "@/lib/db/migrations/schema";
import { membersOfWorkspaces, users, workspaceInvitations } from "@/lib/db/migrations/schema";
import { createLoopsContact } from "@/lib/loops";
import PostHogClient from "@/lib/posthog/server";
import { BASE_PATH } from "@/lib/utils";

import { Feature, isFeatureEnabled } from "./features/features";

const AUTH_SECRET = process.env.BETTER_AUTH_SECRET ?? process.env.NEXTAUTH_SECRET;
const AUTH_URL = process.env.BETTER_AUTH_URL ?? process.env.NEXTAUTH_URL;

// Better Auth's router derives its mount/strip path from `new URL(baseURL).pathname`
// (better-auth/dist/api/index.mjs), and Next.js already strips NEXT_PUBLIC_BASE_PATH
// before the route handler runs. So if a self-hoster sets BETTER_AUTH_URL to their
// full external URL including the sub-path (e.g. https://host/lmnr) — the natural
// thing to do — the router would try to strip `/lmnr` off an already-stripped
// `/api/auth/...` request and 404 EVERY auth route. Pin the server baseURL to the
// ORIGIN so the router always mounts at the default `/api/auth`. The sub-path is
// reintroduced where it's genuinely needed: in-browser client requests (see
// auth-client.ts `baseURL`) and OAuth callback URIs (prefixedCallbackUri below, which
// rebuilds the prefixed `/api/auth/callback/<id>` from AUTH_ORIGIN + BASE_PATH).
const AUTH_ORIGIN = AUTH_URL ? new URL(AUTH_URL).origin : undefined;

// Public URL of the app-server MCP endpoint (e.g. https://api.lmnr.ai/v1/mcp). When set,
// this app also acts as the OAuth 2.1 authorization server for MCP clients.
export const MCP_RESOURCE_URL = process.env.MCP_RESOURCE_URL || undefined;

// Identity scopes only: an MCP token acts as the user, scoped by workspace membership on
// the app-server. Anonymous dynamically-registered clients can't ask for anything else.
const MCP_OAUTH_SCOPES = ["openid", "profile", "email", "offline_access"];

const NO_OAUTH_TOKENS = { accessToken: null, refreshToken: null, idToken: null };

/**
 * Process any pending workspace invitations for the given user.
 * Adds the user to all workspaces they've been invited to, then deletes the invitations.
 */
const processPendingInvitations = async (userId: string, email: string): Promise<void> => {
  const pendingInvitations = await db
    .select({
      id: workspaceInvitations.id,
      workspaceId: workspaceInvitations.workspaceId,
    })
    .from(workspaceInvitations)
    // Match case-insensitively: Better Auth lowercases user emails, but legacy
    // invitation rows may have been stored with the email exactly as typed.
    .where(sql`lower(${workspaceInvitations.email}) = ${email.toLowerCase()}`);

  if (pendingInvitations.length === 0) {
    return;
  }

  await db.transaction(async (tx) => {
    for (const invitation of pendingInvitations) {
      await tx
        .insert(membersOfWorkspaces)
        .values({
          userId,
          workspaceId: invitation.workspaceId,
          memberRole: "member",
        })
        .onConflictDoNothing();

      await tx.delete(workspaceInvitations).where(eq(workspaceInvitations.id, invitation.id));
    }
  });

  await Promise.all(pendingInvitations.map(({ workspaceId }) => invalidateMemberAccessCache(workspaceId, [userId])));
  // Not awaited: sign-up must not wait on the audit log. `postAuditEvent` never throws.
  void Promise.all(
    pendingInvitations.map(({ workspaceId }) =>
      postAuditEvent({
        userId,
        workspaceId,
        resource: "member",
        action: "join",
        outcome: "success",
        resourceId: userId,
        resourceLabel: email,
      })
    )
  );
};

const trackUserCreated = (email: string): void => {
  try {
    const client = PostHogClient();
    if (!client) return;

    const createdAt = new Date().toISOString();
    client.capture({
      distinctId: email,
      event: "auth:user_created",
      properties: {
        $set_once: {
          created_at: createdAt,
        },
      },
    });
  } catch {
    // Analytics failures must never break login.
  }
};

const getSocialProviders = (): NonNullable<BetterAuthOptions["socialProviders"]> => {
  const providers: NonNullable<BetterAuthOptions["socialProviders"]> = {};
  if (isFeatureEnabled(Feature.GITHUB_AUTH)) {
    providers.github = {
      clientId: process.env.AUTH_GITHUB_ID!,
      clientSecret: process.env.AUTH_GITHUB_SECRET!,
      // Social providers derive redirect_uri from `${context.baseURL}/callback/<id>`,
      // and baseURL is pinned to the origin (AUTH_ORIGIN), so under a sub-path deploy
      // the callback would drop the prefix and the IdP redirect_uri match fails. Pin
      // it explicitly to the prefixed callback path, same as the generic-OAuth providers.
      redirectURI: prefixedCallbackUri("github"),
      // Re-sync name/avatar from the IdP on every sign-in. The IdP is the sole
      // source of truth (no in-app profile editing), so this is safe and also
      // backfills avatars for users created before they had a picture (parity
      // with the legacy NextAuth `updateUserAvatar` backfill). Fields the IdP
      // omits are left untouched by the drizzle adapter, so an absent picture
      // won't clear an existing avatar.
      overrideUserInfoOnSignIn: true,
    };
  }
  if (isFeatureEnabled(Feature.GOOGLE_AUTH)) {
    providers.google = {
      clientId: process.env.AUTH_GOOGLE_ID!,
      clientSecret: process.env.AUTH_GOOGLE_SECRET!,
      redirectURI: prefixedCallbackUri("google"),
      overrideUserInfoOnSignIn: true,
    };
  }
  return providers;
};

// Build the OAuth redirect_uri as `<origin><base-path>/api/auth/callback/<id>`.
//
// Path: pin to the NextAuth-style path (`/api/auth/callback/<id>`) self-hosters
// already registered with their IdP. Where the legacy id differs from Better Auth's
// (Azure's `azure-ad`, Okta's SSO callback) app/api/auth/[...all]/route.ts remaps the
// inbound hit to the right handler.
//
// Prefix: derive the sub-path from the build-time-baked BASE_PATH (NEXT_PUBLIC_BASE_PATH),
// NOT from AUTH_URL. The whole point of this dynamic resolution is that an operator
// running under a sub-path does NOT have to put it in BETTER_AUTH_URL — they keep
// BETTER_AUTH_URL as their bare origin (`https://app.company.com`) and the prefix is
// recovered from BASE_PATH. Deriving the callback from AUTH_URL would drop the prefix →
// the IdP redirects to the unprefixed `/api/auth/callback/<id>`, which the reverse proxy
// doesn't forward → 404. No-op (empty BASE_PATH) when root-served.
const prefixedCallbackUri = (providerId: string) => `${AUTH_ORIGIN}${BASE_PATH}/api/auth/callback/${providerId}`;

const getGenericOAuthConfig = () => {
  const config = [];
  if (isFeatureEnabled(Feature.AZURE_AUTH)) {
    config.push(
      microsoftEntraId({
        clientId: process.env.AUTH_AZURE_AD_CLIENT_ID!,
        clientSecret: process.env.AUTH_AZURE_AD_CLIENT_SECRET!,
        tenantId: process.env.AUTH_AZURE_AD_TENANT_ID!,
        redirectURI: prefixedCallbackUri("azure-ad"),
        // PKCE on (NextAuth parity + OAuth 2.1): genericOAuth always sends a
        // code_verifier at token exchange, so without a code_challenge at
        // authorize the IdP rejects with invalid_grant. Required for OIDC here.
        pkce: true,
        // Re-sync name/avatar from the IdP on every sign-in (parity with the
        // legacy `updateUserAvatar` backfill). See getSocialProviders above.
        overrideUserInfo: true,
      })
    );
  }
  if (isFeatureEnabled(Feature.KEYCLOAK_AUTH)) {
    config.push(
      keycloak({
        clientId: process.env.AUTH_KEYCLOAK_ID!,
        clientSecret: process.env.AUTH_KEYCLOAK_SECRET!,
        issuer: process.env.AUTH_KEYCLOAK_ISSUER!,
        redirectURI: prefixedCallbackUri("keycloak"),
        pkce: true,
        overrideUserInfo: true,
      })
    );
  }
  return config;
};

// OAuth 2.1 authorization server for MCP clients (Claude Code, Cursor, Codex), which
// discover it from the app-server's RFC 9728 metadata and register themselves (RFC 7591).
// Access tokens are `at+jwt` JWTs signed by the jwt plugin with `aud` = MCP_RESOURCE_URL.
const getMcpPlugins = () => {
  if (!MCP_RESOURCE_URL) return [];
  return [
    mcp({
      resource: MCP_RESOURCE_URL,
      // The plugin redirects to these verbatim and baseURL is origin-only, so prefix them.
      loginPage: `${BASE_PATH}/sign-in`,
      consentPage: `${BASE_PATH}/oauth/consent`,
      scopes: MCP_OAUTH_SCOPES,
      clientRegistrationDefaultScopes: MCP_OAUTH_SCOPES,
      allowDynamicClientRegistration: true,
      allowUnauthenticatedClientRegistration: true,
      // Native MCP clients register loopback / custom-scheme redirect URIs without an
      // application_type; "infer" treats those as native instead of rejecting them.
      clientRegistrationDefaultApplicationType: "infer",
      // No client_credentials: every token must act for a signed-in user.
      grantTypes: ["authorization_code", "refresh_token"],
    }),
  ];
};

const getOktaPlugins = () => {
  if (!isFeatureEnabled(Feature.OKTA_AUTH)) return [];
  const scimEnabled = isFeatureEnabled(Feature.SSO_MANAGED_MEMBERSHIP);
  // A shared SSO redirectURI keeps Okta's registered callback; the auth route remaps it
  // to the plugin's shared /sso/callback endpoint.
  const sso = oktaSSO({ redirectURI: prefixedCallbackUri(OKTA_PROVIDER_ID), scimEnabled });
  return scimEnabled ? [sso, oktaSCIM()] : [sso];
};

export const auth = betterAuth({
  secret: AUTH_SECRET,
  baseURL: AUTH_ORIGIN,
  // SSO discovery only fetches from trusted origins.
  trustedOrigins: isFeatureEnabled(Feature.OKTA_AUTH) ? [oktaIssuerOrigin()] : undefined,
  // SCIM is bearer-authenticated and Okta bursts requests from a few IPs during imports.
  rateLimit: { customRules: { "/scim/v2/**": false } },
  session: {
    // Verify session from a signed cookie instead of the DB; revocation lags up to maxAge.
    cookieCache: {
      enabled: true,
      maxAge: 5 * 60,
    },
  },
  // Reuse the existing `users` row id (uuid, DB default). Generating a uuid here
  // keeps every Better-Auth-managed id (session/account/verification/jwks, all
  // `text`) valid for the `uuid` users.id column and its FKs across the schema.
  advanced: {
    database: {
      generateId: () => randomUUID(),
    },
  },
  database: drizzleAdapter(authDb, {
    provider: "pg",
    schema,
    usePlural: true,
    // Required by the SSO resolveUser and SCIM plugins. Our own `db` queries are unaffected.
    transaction: true,
  }),
  user: {
    // Our column is `avatar_url`; Better Auth's user model field is `image`.
    fields: {
      image: "avatarUrl",
    },
  },
  account: {
    accountLinking: {
      enabled: true,
      trustedProviders: ["github", "google", "microsoft-entra-id", "okta", "keycloak"],
    },
  },
  socialProviders: getSocialProviders(),
  plugins: [
    genericOAuth({ config: getGenericOAuthConfig() }),
    ...getOktaPlugins(),
    // Preserve a verifiable JWT for any consumer that expects one (parity with
    // the legacy NextAuth JWT session). Exposes /api/auth/token + /api/auth/jwks.
    jwt({
      // `usePlural: true` on the drizzle adapter appends "s" to each model name.
      // The jwt plugin's model is already plural (`jwks`), so it becomes `jwkss`
      // (no such table). Set the singular base so pluralization yields `jwks`.
      schema: {
        jwks: {
          modelName: "jwk",
        },
      },
      // Nothing reads the `set-auth-jwt` header; /api/auth/token stays for lmnr-cli.
      disableSettingJwtHeader: true,
      jwt: {
        definePayload: ({ user }) => ({
          userId: user.id,
          name: user.name,
          email: user.email,
        }),
      },
    }),
    // Accept Authorization: Bearer <session-token>.<hmac> so the device-flow access
    // token round-trips through getSession(). Requiring the signature means a raw
    // `sessions.token` read from the database is not a credential on its own.
    bearer({ requireSignature: true }),
    // RFC 8628 device authorization for the CLI. /api/auth/device/{code,token}
    // run the protocol; /api/auth/device + /api/auth/device/{approve,deny} drive
    // the browser approval page at /device.
    deviceAuthorization({
      // Better Auth resolves this via `new URL(verificationUri, baseURL)`, and
      // baseURL is origin-only (AUTH_ORIGIN) — a bare `/device` would replace the
      // whole path and drop the baked sub-path, pointing the CLI at the unprefixed
      // (404ing) `/device`. Prefix with BASE_PATH so the RFC 8628 verification_uri
      // is `<origin><base>/device`; no-op (`/device`) when root-served.
      verificationUri: `${BASE_PATH}/device`,
      expiresIn: "15m",
      interval: "5s",
      userCodeLength: 8,
      deviceCodeLength: 40,
      validateClient: async (clientId: string) => clientId === "lmnr-cli",
      schema: {
        deviceCode: { modelName: "deviceCode" },
      },
    }),
    // Passwordless local-email sign-in (self-hosted convenience); only mounted
    // when no real IdP is configured, matching the legacy Credentials provider.
    ...(isFeatureEnabled(Feature.EMAIL_AUTH) ? [localEmail()] : []),
    ...getMcpPlugins(),
    // Keep Set-Cookie working from Next.js server actions / route handlers.
    nextCookies(),
  ],
  databaseHooks: {
    // Sign-in only needs the IdP's identity, so never store its tokens. Every account
    // write (social, generic OAuth, SSO, linking) goes through these two hooks.
    account: {
      create: {
        before: async (account) => ({ data: { ...account, ...NO_OAUTH_TOKENS } }),
      },
      update: {
        before: async (account) => ({ data: { ...account, ...NO_OAUTH_TOKENS } }),
      },
    },
    user: {
      create: {
        after: async (user) => {
          trackUserCreated(user.email);
          await createLoopsContact({
            email: user.email,
            userId: user.id,
            name: user.name,
            createdAt: user.createdAt,
          });
        },
      },
    },
    session: {
      create: {
        after: async (session) => {
          // In self-hosted mode (no email sending) auto-accept pending workspace
          // invitations on every sign-in. With SEND_EMAIL (cloud), invitations
          // go through the explicit email accept/decline flow instead. Under SSO-managed
          // membership, SCIM is the only way in, so leftover invitations are ignored.
          if (!isFeatureEnabled(Feature.SEND_EMAIL) && !isFeatureEnabled(Feature.SSO_MANAGED_MEMBERSHIP)) {
            const [user] = await db
              .select({ email: users.email })
              .from(users)
              .where(eq(users.id, session.userId))
              .limit(1);
            if (user) {
              await processPendingInvitations(session.userId, user.email);
            }
          }
        },
      },
    },
  },
});
