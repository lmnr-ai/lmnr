import { withSentryConfig } from "@sentry/nextjs/config";
import { type NextConfig } from "next";

// Baked at BUILD time (not a runtime flip) — Next inlines basePath into the
// standalone bundle's asset URLs. Empty/unset => root-served (the regular
// `frontend-ee` image is byte-identical). The `frontend-ee-basepath` image is
// built with NEXT_PUBLIC_BASE_PATH=/lmnr so self-hosters can reverse-proxy
// Laminar under a sub-path without a dedicated domain.
const basePath = process.env.NEXT_PUBLIC_BASE_PATH || undefined;

// AI search answers link to misspelled or invented /article slugs. Each target maps to the slugs that should land on it;
// "" is the /article index. Never list a slug that is a real article: the redirect runs before the page and would shadow it.
const articleRedirects: Record<string, string[]> = {
  "langfuse-alternatives-2026": [
    "langfuse-alternatives",
    "langfuse-alternative",
    "langfuse-altern-2026",
    "laminar-sh/article/langfuse-alternatives-2026",
  ],
  "langsmith-alternatives-2026": [
    "langsmith-alternatives",
    "langsmith-alternativ-2026",
    "langsmith_alternatives-2026",
    "langsmith-alternatives-agent-observability",
  ],
  "top-6-agent-observability-platforms": [
    "top-6-agent-observability-platform",
    "top-6-agent-observability-tools",
    "type-6-agent-observability-platforms",
    "top-agent-observability-platforms",
    "top-agent-observability-platforms-2026-a-developer-ranking",
  ],
  "best-ai-agent-evaluation-platforms": [
    "best-agent-evaluation-platforms-2026-9-tools-compared",
    "best-ai-agent-evaluation-platforms-9-tools-compared",
    "best-ai-agent-evaluation-platforms-in-2026-9-Tools-Compared",
  ],
  "braintrust-alternatives-2026": ["braintrust-alternatives"],
  "arize-phoenix-alternatives-2026": ["arize-phoenix-alternatives"],
  "": ["last-article-or-similar", "link_prompt_content"],
};

const nextConfig: NextConfig = {
  basePath,
  deploymentId: process.env.NEXT_DEPLOYMENT_ID || undefined,
  env: {
    LAMINAR_CLOUD: process.env.LAMINAR_CLOUD,
  },
  reactStrictMode: false,
  logging: {
    fetches: {
      fullUrl: true,
    },
  },
  // Pi lazily imports node builtins by computed specifier, which bundling turns into unhandled rejections; chord is
  // external too so routes and pi-durable share one copy.
  serverExternalPackages: [
    "@lmnr-ai/lmnr",
    "@sentry/nextjs",
    "@earendil-works/chord",
    "@earendil-works/pi-ai",
    "@earendil-works/pi-durable",
  ],
  output: "standalone",
  // Policy markdown is read with fs at request time, which the standalone
  // file tracer can't see — without this the .md files are missing in the
  // production image and /policies/* 500s.
  outputFileTracingIncludes: {
    // Key is a minimatch glob over route names; "[slug]" would parse as a
    // character class, so match the whole segment with a wildcard.
    "/policies/*": ["./lib/policies/content/*.md"],
  },
  async redirects() {
    return Object.entries(articleRedirects).flatMap(([target, sources]) =>
      sources.map((source) => ({
        source: `/article/${source}`,
        destination: target ? `/article/${target}` : "/article",
        permanent: true,
      }))
    );
  },
  async rewrites() {
    // Forward LEGACY NextAuth callbacks whose ids differ from Better Auth's so
    // self-hosted Okta/Azure SSO keeps working with no IdP change (paired with the
    // pinned redirectURI in lib/auth.ts). `beforeFiles` to beat the `/api/auth/[...all]`
    // catch-all. Okta goes through the SSO plugin's shared callback, which reads the
    // provider from the OAuth state; keycloak already matches `/callback/:id`.
    return {
      beforeFiles: [
        { source: "/api/auth/callback/okta", destination: "/api/auth/sso/callback" },
        { source: "/api/auth/callback/azure-ad", destination: "/api/auth/callback/microsoft-entra-id" },
      ],
    };
  },
  async headers() {
    return [
      {
        source: "/(.*)",
        headers: [
          {
            key: "X-Frame-Options",
            value: "DENY",
          },
          {
            key: "Content-Security-Policy",
            // base-uri is intentionally omitted: rrweb-player rebuilds browser session snapshots by injecting a <base href="<recorded-origin>"> so relative URLs inside the captured DOM resolve against the original site. base-uri 'self' blocked that and the replay lost every relative asset.
            value:
              "default-src 'self'; script-src 'self' 'unsafe-inline' 'unsafe-eval' https://unpkg.com https://esm.sh https://cdn.jsdelivr.net https://p.laminar.sh https://us.i.posthog.com https://www.gstatic.com http://www.gstatic.com; worker-src 'self' blob: https://unpkg.com; style-src 'self' 'unsafe-inline' https://fonts.googleapis.com https: data:; font-src 'self' https: data:; img-src 'self' data: https: blob:; connect-src 'self' https: wss: ws: https://p.laminar.sh https://us.i.posthog.com https://github.com https://api.github.com; frame-src 'self' https://www.youtube-nocookie.com; media-src 'self' https://*.mux.com https://*.muxed.com blob:; object-src 'none'; form-action 'self' https://github.com; frame-ancestors 'none';",
          },
          {
            key: "X-Content-Type-Options",
            value: "nosniff",
          },
          {
            key: "Referrer-Policy",
            value: "strict-origin-when-cross-origin",
          },
          {
            key: "Strict-Transport-Security",
            value: "max-age=31536000; includeSubDomains; preload",
          },
          {
            key: "Permissions-Policy",
            value: "camera=(), microphone=(), geolocation=(self), interest-cohort=()",
          },
        ],
      },
    ];
  },
  images: {
    remotePatterns: [
      {
        protocol: "https",
        hostname: "avatars.githubusercontent.com",
        port: "",
        pathname: "/u/**",
      },
      {
        protocol: "https",
        hostname: "lh3.googleusercontent.com",
        port: "",
        pathname: "/a/**",
      },
    ],
    unoptimized: true, // remove dependency on sharp, serve pictures unoptimized
  },

  // react-pdf's pdfjs reaches for the optional native `canvas` module: stub it out of the
  // browser bundle, keep it external on the server.
  webpack: (config, { isServer }) => {
    config.resolve.alias["canvas"] = false;

    if (isServer) {
      config.externals.push({
        canvas: "commonjs canvas",
      });
    }
    return config;
  },

  // Only `dev` runs Turbopack; `build` passes --webpack, so both bundler blocks are live.
  turbopack: {
    resolveExtensions: [".ts", ".tsx", ".js", ".jsx", ".json", ".css", ".scss"],
  },
};

if (process.env.ENVIRONMENT === "PRODUCTION" && process.env.FRONTEND_SENTRY_DSN) {
  module.exports = withSentryConfig(nextConfig, {
    // For all available options, see:
    // https://docs.sentry.io/platforms/javascript/guides/nextjs/configuration/build/

    org: process.env.SENTRY_ORG,
    project: process.env.FRONTEND_SENTRY_PROJECT,
    authToken: process.env.SENTRY_AUTH_TOKEN,

    // Only print logs for uploading source maps in CI
    silent: true,

    // For all available options, see:
    // https://docs.sentry.io/platforms/javascript/guides/nextjs/manual-setup/

    // Upload a larger set of source maps for prettier stack traces (increases build time)
    widenClientFileUpload: true,

    // Route browser requests to Sentry through a Next.js rewrite to circumvent ad-blockers.
    // This can increase your server load as well as your hosting bill.
    // Note: Check that the configured route will not match with your Next.js middleware, otherwise reporting of client-
    // side errors will fail.
    tunnelRoute: "/monitoring",

    // Tree-shake Sentry logger statements to reduce bundle size.
    webpack: {
      treeshake: {
        removeDebugLogging: true,
      },
    },
    bundleSizeOptimizations: {
      excludeDebugStatements: true,
    },
  });
} else {
  module.exports = nextConfig;
}
