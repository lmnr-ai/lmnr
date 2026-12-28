import {
  pgTable,
  foreignKey,
  uuid,
  timestamp,
  text,
  unique,
  bigint,
  jsonb,
  smallint,
  doublePrecision,
  index,
  pgPolicy,
  boolean,
  integer,
  real,
  uniqueIndex,
  primaryKey,
  pgEnum,
  check,
  json,
} from "drizzle-orm/pg-core";
import { sql } from "drizzle-orm";

export const spanType = pgEnum("span_type", [
  "DEFAULT",
  "LLM",
  "PIPELINE",
  "EXECUTOR",
  "EVALUATOR",
  "EVALUATION",
  "TOOL",
  "HUMAN_EVALUATOR",
  "EVENT",
]);
export const tagSource = pgEnum("tag_source", ["MANUAL", "AUTO", "CODE"]);
export const traceType = pgEnum("trace_type", ["DEFAULT", "EVENT", "EVALUATION", "PLAYGROUND"]);
export const workspaceRole = pgEnum("workspace_role", ["member", "owner", "admin"]);

export const datasetParquets = pgTable(
  "dataset_parquets",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    datasetId: uuid("dataset_id").notNull(),
    parquetPath: text("parquet_path").notNull(),
    jobId: uuid("job_id").notNull(),
    name: text(),
    projectId: uuid("project_id").notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.datasetId],
      foreignColumns: [datasets.id],
      name: "dataset_parquets_dataset_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "dataset_parquets_project_id_fkey",
    }).onDelete("cascade"),
  ]
);

export const workspaceHardLimitNotifications = pgTable(
  "workspace_hard_limit_notifications",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    workspaceId: uuid("workspace_id").notNull(),
    usageItem: text("usage_item").notNull(),
    lastNotifiedAt: timestamp("last_notified_at", { withTimezone: true, mode: "string" }),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.workspaceId],
      foreignColumns: [workspaces.id],
      name: "workspace_hard_limit_notifications_workspace_id_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
    unique("workspace_hard_limit_notif_workspace_id_usage_item_unique").on(table.workspaceId, table.usageItem),
  ]
);

export const workspaceUsageLimits = pgTable(
  "workspace_usage_limits",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    workspaceId: uuid("workspace_id").notNull(),
    limitType: text("limit_type").notNull(),
    // You can use { mode: "bigint" } if numbers are exceeding js number limitations
    limitValue: bigint("limit_value", { mode: "number" }).notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.workspaceId],
      foreignColumns: [workspaces.id],
      name: "workspace_usage_limits_workspace_id_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
    unique("workspace_usage_limits_workspace_id_limit_type_unique").on(table.workspaceId, table.limitType),
  ]
);

export const workspaceUsageWarnings = pgTable(
  "workspace_usage_warnings",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    workspaceId: uuid("workspace_id").notNull(),
    usageItem: text("usage_item").notNull(),
    // You can use { mode: "bigint" } if numbers are exceeding js number limitations
    limitValue: bigint("limit_value", { mode: "number" }).notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    lastNotifiedAt: timestamp("last_notified_at", { withTimezone: true, mode: "string" }),
  },
  (table) => [
    foreignKey({
      columns: [table.workspaceId],
      foreignColumns: [workspaces.id],
      name: "workspace_usage_warnings_workspace_id_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
    unique("workspace_usage_warnings_workspace_id_usage_item_limit_value_un").on(
      table.workspaceId,
      table.usageItem,
      table.limitValue
    ),
  ]
);

export const signals = pgTable(
  "signals",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    projectId: uuid("project_id").notNull(),
    name: text().notNull(),
    prompt: text().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    metadata: jsonb().default({}).notNull(),
    // Newest `signal_versions.version` row.
    version: integer().default(1).notNull(),
    llmProfileId: uuid("llm_profile_id"),
    llmModel: text("llm_model"),
    // `SignalField[]` (`lib/signals/fields.ts`): the signal's output, one payload key per field.
    fields: jsonb().notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "signals_project_id_fkey",
    }).onDelete("cascade"),
    // RESTRICT: a profile/model in use cannot be deleted; the UI surfaces "used by N signals".
    foreignKey({
      columns: [table.llmProfileId, table.llmModel],
      foreignColumns: [llmProfileModels.profileId, llmProfileModels.name],
      name: "signals_llm_profile_model_fkey",
    }).onDelete("restrict"),
    unique("signals_project_id_name_key").on(table.projectId, table.name),
    check("signals_llm_profile_pair_check", sql`(llm_profile_id IS NULL) = (llm_model IS NULL)`),
  ]
);

export const signalVersions = pgTable(
  "signal_versions",
  {
    projectId: uuid("project_id").notNull(),
    signalId: uuid("signal_id").notNull(),
    version: integer().notNull(),
    definition: jsonb().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "signal_versions_project_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.signalId],
      foreignColumns: [signals.id],
      name: "signal_versions_signal_id_fkey",
    }).onDelete("cascade"),
    primaryKey({ columns: [table.signalId, table.version], name: "signal_versions_pkey" }),
  ]
);

// Reviewer notes. Every write mints a signal version that snapshots the full list.
export const signalNotes = pgTable(
  "signal_notes",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    projectId: uuid("project_id").notNull(),
    signalId: uuid("signal_id").notNull(),
    content: text().notNull(),
    createdBy: uuid("created_by"),
    updatedBy: uuid("updated_by"),
    // ClickHouse signal_events row the note responds to; no FK across stores.
    sourceEventId: uuid("source_event_id"),
    sourceTraceId: uuid("source_trace_id"),
    sourceEventSnapshot: jsonb("source_event_snapshot"),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    updatedAt: timestamp("updated_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [
    index("signal_notes_project_signal_created_idx").using(
      "btree",
      table.projectId.asc().nullsLast().op("uuid_ops"),
      table.signalId.asc().nullsLast().op("uuid_ops"),
      table.createdAt.asc().nullsLast().op("timestamptz_ops")
    ),
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "signal_notes_project_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.signalId],
      foreignColumns: [signals.id],
      name: "signal_notes_signal_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.createdBy],
      foreignColumns: [users.id],
      name: "signal_notes_created_by_fkey",
    }).onDelete("set null"),
    foreignKey({
      columns: [table.updatedBy],
      foreignColumns: [users.id],
      name: "signal_notes_updated_by_fkey",
    }).onDelete("set null"),
  ]
);

// One row per time a cluster was marked resolved; reopening stamps reopened_at. A cluster
// can be resolved many times, and is resolved now iff it has a row with reopened_at null.
// cluster_id is a ClickHouse signal_event_clusters id (L1+, which are never deleted); no FK.
export const signalClusterResolutions = pgTable(
  "signal_cluster_resolutions",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    projectId: uuid("project_id").notNull(),
    signalId: uuid("signal_id").notNull(),
    clusterId: uuid("cluster_id").notNull(),
    resolvedBy: uuid("resolved_by"),
    resolvedAt: timestamp("resolved_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    reopenedBy: uuid("reopened_by"),
    reopenedAt: timestamp("reopened_at", { withTimezone: true, mode: "string" }),
    resolvedAutomatically: boolean("resolved_automatically").default(false).notNull(),
    reopenedAutomatically: boolean("reopened_automatically").default(false).notNull(),
  },
  (table) => [
    index("signal_cluster_resolutions_project_signal_idx").using(
      "btree",
      table.projectId.asc().nullsLast().op("uuid_ops"),
      table.signalId.asc().nullsLast().op("uuid_ops")
    ),
    uniqueIndex("signal_cluster_resolutions_one_open_idx")
      .using("btree", table.clusterId.asc().nullsLast().op("uuid_ops"))
      .where(sql`(reopened_at IS NULL)`),
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "signal_cluster_resolutions_project_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.signalId],
      foreignColumns: [signals.id],
      name: "signal_cluster_resolutions_signal_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.resolvedBy],
      foreignColumns: [users.id],
      name: "signal_cluster_resolutions_resolved_by_fkey",
    }).onDelete("set null"),
    foreignKey({
      columns: [table.reopenedBy],
      foreignColumns: [users.id],
      name: "signal_cluster_resolutions_reopened_by_fkey",
    }).onDelete("set null"),
  ]
);

// Archived clusters: hidden from Active and Resolved and never get new reports. Unarchiving deletes the row.
export const signalClusterArchives = pgTable(
  "signal_cluster_archives",
  {
    clusterId: uuid("cluster_id").primaryKey().notNull(),
    projectId: uuid("project_id").notNull(),
    signalId: uuid("signal_id").notNull(),
    archivedBy: uuid("archived_by"),
    archivedAt: timestamp("archived_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [
    index("signal_cluster_archives_project_signal_idx").using(
      "btree",
      table.projectId.asc().nullsLast().op("uuid_ops"),
      table.signalId.asc().nullsLast().op("uuid_ops")
    ),
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "signal_cluster_archives_project_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.signalId],
      foreignColumns: [signals.id],
      name: "signal_cluster_archives_signal_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.archivedBy],
      foreignColumns: [users.id],
      name: "signal_cluster_archives_archived_by_fkey",
    }).onDelete("set null"),
  ]
);

// When each user last opened each cluster's report. A cluster is unread for a user when it
// has events newer than last_viewed_at, or no row at all.
export const signalClusterViews = pgTable(
  "signal_cluster_views",
  {
    userId: uuid("user_id").notNull(),
    clusterId: uuid("cluster_id").notNull(),
    projectId: uuid("project_id").notNull(),
    signalId: uuid("signal_id").notNull(),
    lastViewedAt: timestamp("last_viewed_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [
    primaryKey({ columns: [table.userId, table.clusterId], name: "signal_cluster_views_pkey" }),
    index("signal_cluster_views_user_project_idx").using(
      "btree",
      table.userId.asc().nullsLast().op("uuid_ops"),
      table.projectId.asc().nullsLast().op("uuid_ops")
    ),
    foreignKey({
      columns: [table.userId],
      foreignColumns: [users.id],
      name: "signal_cluster_views_user_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "signal_cluster_views_project_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.signalId],
      foreignColumns: [signals.id],
      name: "signal_cluster_views_signal_id_fkey",
    }).onDelete("cascade"),
  ]
);

// The Laminar Agent's report on an L1 cluster: one per cluster, rewritten when regenerated.
export const signalClusterReports = pgTable(
  "signal_cluster_reports",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    clusterId: uuid("cluster_id").notNull(),
    projectId: uuid("project_id").notNull(),
    signalId: uuid("signal_id").notNull(),
    status: text().notNull(),
    content: text(),
    error: text(),
    sessionId: uuid("session_id"),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    updatedAt: timestamp("updated_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [
    index("signal_cluster_reports_project_signal_idx").using(
      "btree",
      table.projectId.asc().nullsLast().op("uuid_ops"),
      table.signalId.asc().nullsLast().op("uuid_ops")
    ),
    index("signal_cluster_reports_cluster_created_idx").using(
      "btree",
      table.clusterId.asc().nullsLast().op("uuid_ops"),
      table.createdAt.desc().nullsFirst().op("timestamptz_ops")
    ),
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "signal_cluster_reports_project_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.signalId],
      foreignColumns: [signals.id],
      name: "signal_cluster_reports_signal_id_fkey",
    }).onDelete("cascade"),
  ]
);

export const tracesAgentMessages = pgTable(
  "traces_agent_messages",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    role: text().notNull(),
    parts: jsonb().notNull(),
    chatId: uuid("chat_id").notNull(),
    traceId: uuid("trace_id").notNull(),
    projectId: uuid("project_id").notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "traces_agent_messages_project_id_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
  ]
);

export const slackIntegrations = pgTable(
  "slack_integrations",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    token: text().notNull(),
    teamId: text("team_id").notNull(),
    teamName: text("team_name"),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    nonceHex: text("nonce_hex").notNull(),
    workspaceId: uuid("workspace_id").notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.workspaceId],
      foreignColumns: [workspaces.id],
      name: "slack_integrations_workspace_id_fkey",
    }).onDelete("cascade"),
    unique("slack_integrations_workspace_id_key").on(table.workspaceId),
  ]
);

export const githubIntegrations = pgTable(
  "github_integrations",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    workspaceId: uuid("workspace_id").notNull(),
    installationId: bigint("installation_id", { mode: "number" }).notNull(),
    accountId: bigint("account_id", { mode: "number" }).notNull(),
    accountLogin: text("account_login").notNull(),
    accountType: text("account_type").notNull(),
    suspendedAt: timestamp("suspended_at", { withTimezone: true, mode: "string" }),
    createdBy: uuid("created_by"),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.workspaceId],
      foreignColumns: [workspaces.id],
      name: "github_integrations_workspace_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.createdBy],
      foreignColumns: [users.id],
      name: "github_integrations_created_by_fkey",
    }).onDelete("set null"),
    unique("github_integrations_workspace_id_key").on(table.workspaceId),
    unique("github_integrations_installation_id_key").on(table.installationId),
  ]
);

// One per project: what the Laminar Agent's sandbox is set up with.
export const projectEnvironments = pgTable(
  "project_environments",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    projectId: uuid("project_id").notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    updatedAt: timestamp("updated_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "project_environments_project_id_fkey",
    }).onDelete("cascade"),
    unique("project_environments_project_id_key").on(table.projectId),
  ]
);

export const projectEnvironmentRepos = pgTable(
  "project_environment_repos",
  {
    environmentId: uuid("environment_id").notNull(),
    integrationId: uuid("integration_id").notNull(),
    repoId: bigint("repo_id", { mode: "number" }).notNull(),
    repoFullName: text("repo_full_name").notNull(),
    defaultRef: text("default_ref"),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [
    primaryKey({ columns: [table.environmentId, table.repoId], name: "project_environment_repos_pkey" }),
    foreignKey({
      columns: [table.environmentId],
      foreignColumns: [projectEnvironments.id],
      name: "project_environment_repos_environment_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.integrationId],
      foreignColumns: [githubIntegrations.id],
      name: "project_environment_repos_integration_id_fkey",
    }).onDelete("cascade"),
    index("project_environment_repos_repo_id_idx").using("btree", table.repoId.asc().nullsLast()),
  ]
);

export const projectEnvironmentLlmProfiles = pgTable(
  "project_environment_llm_profiles",
  {
    environmentId: uuid("environment_id").notNull(),
    llmProfileId: uuid("llm_profile_id").notNull(),
  },
  (table) => [
    primaryKey({
      columns: [table.environmentId, table.llmProfileId],
      name: "project_environment_llm_profiles_pkey",
    }),
    foreignKey({
      columns: [table.environmentId],
      foreignColumns: [projectEnvironments.id],
      name: "project_environment_llm_profiles_environment_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.llmProfileId],
      foreignColumns: [llmProfiles.id],
      name: "project_environment_llm_profiles_llm_profile_id_fkey",
    }).onDelete("cascade"),
  ]
);

export const evaluators = pgTable(
  "evaluators",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    projectId: uuid("project_id").notNull(),
    name: text().notNull(),
    evaluatorType: text("evaluator_type").notNull(),
    definition: jsonb().default({}),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "evaluators_project_id_fkey",
    }).onDelete("cascade"),
  ]
);

export const evaluatorSpanPaths = pgTable(
  "evaluator_span_paths",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    evaluatorId: uuid("evaluator_id").notNull(),
    spanPath: jsonb("span_path").default({}),
    projectId: uuid("project_id").notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.evaluatorId],
      foreignColumns: [evaluators.id],
      name: "evaluator_span_paths_evaluator_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "evaluator_span_paths_project_id_fkey",
    }).onDelete("cascade"),
  ]
);

export const evaluatorScores = pgTable(
  "evaluator_scores",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    evaluatorId: uuid("evaluator_id"),
    spanId: uuid("span_id").notNull(),
    score: doublePrecision().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    projectId: uuid("project_id").notNull(),
    name: text().notNull(),
    source: text().notNull(),
    metadata: jsonb().default({}),
  },
  (table) => [
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "evaluator_scores_project_id_fkey",
    }).onDelete("cascade"),
  ]
);

export const workspaceInvitations = pgTable(
  "workspace_invitations",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    workspaceId: uuid("workspace_id").defaultRandom().notNull(),
    email: text().default("").notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.workspaceId],
      foreignColumns: [workspaces.id],
      name: "workspace_invitations_workspace_id_fkey",
    }).onDelete("cascade"),
  ]
);

export const modelCosts = pgTable(
  "model_costs",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    updatedAt: timestamp("updated_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    model: text().notNull(),
    costs: jsonb().default({}).notNull(),
  },
  (table) => [unique("model_costs_model_unique").on(table.model)]
);

export const agents = pgTable(
  "agents",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    projectId: uuid("project_id").notNull(),
    agentHash: text("agent_hash").notNull(),
    name: text(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    taggedUntil: bigint("tagged_until", { mode: "number" }),
    ingestedUntil: bigint("ingested_until", { mode: "number" }),
    currentVersionId: uuid("current_version_id"),
    releaseMode: boolean("release_mode").default(false).notNull(),
    definition: jsonb(),
    githubRepoId: bigint("github_repo_id", { mode: "number" }),
    githubRepoFullName: text("github_repo_full_name"),
  },
  (table) => [
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "agents_project_id_fkey",
    }).onDelete("cascade"),
    unique("agents_project_id_agent_hash_key").on(table.projectId, table.agentHash),
  ]
);

export const agentVersions = pgTable(
  "agent_versions",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    projectId: uuid("project_id").notNull(),
    agentId: uuid("agent_id").notNull(),
    versionHash: text("version_hash").notNull(),
    versionNumber: integer("version_number").notNull(),
    coreLines: bigint("core_lines", { mode: "number" }).array().notNull(),
    systemPrompt: text("system_prompt").default("").notNull(),
    toolDefinitions: text("tool_definitions").default("").notNull(),
    source: jsonb(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    deletedAt: timestamp("deleted_at", { withTimezone: true, mode: "string" }),
    shownVersionHash: text("shown_version_hash"),
  },
  (table) => [
    foreignKey({
      columns: [table.agentId],
      foreignColumns: [agents.id],
      name: "agent_versions_agent_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "agent_versions_project_id_fkey",
    }).onDelete("cascade"),
    unique("agent_versions_project_id_version_hash_key").on(table.projectId, table.versionHash),
    unique("agent_versions_agent_id_version_number_key").on(table.agentId, table.versionNumber),
  ]
);

export const agentVersionModels = pgTable(
  "agent_version_models",
  {
    projectId: uuid("project_id").notNull(),
    agentVersionId: uuid("agent_version_id").notNull(),
    model: text().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.agentVersionId],
      foreignColumns: [agentVersions.id],
      name: "agent_version_models_agent_version_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "agent_version_models_project_id_fkey",
    }).onDelete("cascade"),
    primaryKey({ columns: [table.agentVersionId, table.model], name: "agent_version_models_pkey" }),
  ]
);

export const agentReleases = pgTable(
  "agent_releases",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    projectId: uuid("project_id").notNull(),
    agentId: uuid("agent_id").notNull(),
    release: text().notNull(),
    versionId: uuid("version_id"),
    firstSeen: bigint("first_seen", { mode: "number" }).notNull(),
    backfilledAt: timestamp("backfilled_at", { withTimezone: true, mode: "string" }),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.agentId],
      foreignColumns: [agents.id],
      name: "agent_releases_agent_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "agent_releases_project_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.versionId],
      foreignColumns: [agentVersions.id],
      name: "agent_releases_version_id_fkey",
    }).onDelete("set null"),
    unique("agent_releases_agent_id_release_key").on(table.agentId, table.release),
  ]
);

export const renderTemplates = pgTable(
  "render_templates",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    projectId: uuid("project_id").defaultRandom().notNull(),
    code: text().notNull(),
    name: text().notNull(),
    type: text().default("span").notNull(),
    whereClause: text("where_clause"),
  },
  (table) => [
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "render_templates_project_id_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
  ]
);

export const tracesAgentChats = pgTable(
  "traces_agent_chats",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    traceId: uuid("trace_id").notNull(),
    projectId: uuid("project_id").notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "traces_agent_chats_project_id_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
  ]
);

export const sharedEvals = pgTable(
  "shared_evals",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    projectId: uuid("project_id").defaultRandom().notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "shared_evals_project_id_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
  ]
);

export const apiKeys = pgTable(
  "api_keys",
  {
    apiKey: text("api_key").primaryKey().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    userId: uuid("user_id").notNull(),
    name: text().default("default").notNull(),
  },
  (table) => [
    index("api_keys_user_id_idx").using("btree", table.userId.asc().nullsLast().op("uuid_ops")),
    foreignKey({
      columns: [table.userId],
      foreignColumns: [users.id],
      name: "api_keys_user_id_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
    pgPolicy("Enable insert for authenticated users only", {
      as: "permissive",
      for: "all",
      to: ["service_role"],
      using: sql`true`,
      withCheck: sql`true`,
    }),
  ]
);

export const labelingQueues = pgTable(
  "labeling_queues",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    name: text().notNull(),
    projectId: uuid("project_id").notNull(),
    annotationSchema: jsonb("annotation_schema"),
  },
  (table) => [
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "labeling_queues_project_id_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
  ]
);

export const llmPrices = pgTable("llm_prices", {
  id: uuid().defaultRandom().primaryKey().notNull(),
  createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  updatedAt: timestamp("updated_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  provider: text().notNull(),
  model: text().notNull(),
  inputPricePerMillion: doublePrecision("input_price_per_million").notNull(),
  outputPricePerMillion: doublePrecision("output_price_per_million").notNull(),
  inputCachedPricePerMillion: doublePrecision("input_cached_price_per_million"),
  additionalPrices: jsonb("additional_prices").default({}).notNull(),
});

export const datasets = pgTable(
  "datasets",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    name: text().notNull(),
    projectId: uuid("project_id").defaultRandom().notNull(),
    indexedOn: text("indexed_on"),
  },
  (table) => [
    index("datasets_project_id_hash_idx").using("hash", table.projectId.asc().nullsLast().op("uuid_ops")),
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "datasets_project_id_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
  ]
);

export const datasetsV2 = pgTable(
  "datasets_v2",
  {
    projectId: uuid("project_id").notNull(),
    id: text().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "datasets_v2_project_id_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
    primaryKey({ columns: [table.projectId, table.id], name: "datasets_v2_pkey" }),
  ]
);

export const tasks = pgTable(
  "tasks",
  {
    projectId: uuid("project_id").notNull(),
    datasetId: text("dataset_id").notNull(),
    id: text().notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.projectId, table.datasetId],
      foreignColumns: [datasetsV2.projectId, datasetsV2.id],
      name: "tasks_dataset_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
    primaryKey({ columns: [table.projectId, table.datasetId, table.id], name: "tasks_pkey" }),
  ]
);

export const taskVersions = pgTable(
  "task_versions",
  {
    projectId: uuid("project_id").notNull(),
    datasetId: text("dataset_id").notNull(),
    taskId: text("task_id").notNull(),
    hash: text().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.projectId, table.datasetId, table.taskId],
      foreignColumns: [tasks.projectId, tasks.datasetId, tasks.id],
      name: "task_versions_task_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
    primaryKey({
      columns: [table.projectId, table.datasetId, table.taskId, table.hash],
      name: "task_versions_pkey",
    }),
    index("task_versions_created_at_idx").using(
      "btree",
      table.projectId.asc().nullsLast().op("uuid_ops"),
      table.datasetId.asc().nullsLast().op("text_ops"),
      table.taskId.asc().nullsLast().op("text_ops"),
      table.createdAt.desc().nullsFirst().op("timestamptz_ops")
    ),
  ]
);

export const projects = pgTable(
  "projects",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    name: text().notNull(),
    workspaceId: uuid("workspace_id").notNull(),
    settings: jsonb().default({}).notNull(),
    hasTraces: boolean("has_traces"),
  },
  (table) => [
    index("projects_workspace_id_idx").using("btree", table.workspaceId.asc().nullsLast().op("uuid_ops")),
    foreignKey({
      columns: [table.workspaceId],
      foreignColumns: [workspaces.id],
      name: "projects_workspace_id_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
  ]
);

export const users = pgTable(
  "users",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "date" }).defaultNow().notNull(),
    name: text().notNull(),
    email: text().notNull(),
    subscriptionId: text("subscription_id"),
    avatarUrl: text("avatar_url"),
    updatedAt: timestamp("updated_at", { withTimezone: true, mode: "date" }).defaultNow().notNull(),
    emailVerified: boolean("email_verified").default(false).notNull(),
    preferences: jsonb().default({}).notNull(),
  },
  (table) => [
    unique("users_email_key").on(table.email),
    pgPolicy("Enable insert for authenticated users only", {
      as: "permissive",
      for: "insert",
      to: ["service_role"],
      withCheck: sql`true`,
    }),
  ]
);

export const workspaces = pgTable(
  "workspaces",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    name: text().notNull(),
    // You can use { mode: "bigint" } if numbers are exceeding js number limitations
    tierId: bigint("tier_id", { mode: "number" })
      .default(sql`'1'`)
      .notNull(),
    subscriptionId: text("subscription_id"),
    // You can use { mode: "bigint" } if numbers are exceeding js number limitations
    additionalSeats: bigint("additional_seats", { mode: "number" })
      .default(sql`'0'`)
      .notNull(),
    resetTime: timestamp("reset_time", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    signalCreditRemainingMicroUsd: bigint("signal_credit_remaining_micro_usd", { mode: "number" }).default(5_000_000),
    settings: jsonb().default({}).notNull(),
    trialEndsAt: timestamp("trial_ends_at", { withTimezone: true, mode: "string" }),
  },
  (table) => [
    foreignKey({
      columns: [table.tierId],
      foreignColumns: [subscriptionTiers.id],
      name: "workspaces_tier_id_fkey",
    }).onUpdate("cascade"),
    check(
      "workspaces_signal_credit_remaining_check",
      sql`${table.signalCreditRemainingMicroUsd} IS NULL OR (${table.signalCreditRemainingMicroUsd} >= 0 AND ${table.signalCreditRemainingMicroUsd} <= 5000000)`
    ),
  ]
);

export const providerApiKeys = pgTable(
  "provider_api_keys",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    name: text().notNull(),
    projectId: uuid("project_id").defaultRandom().notNull(),
    nonceHex: text("nonce_hex").notNull(),
    value: text().notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "provider_api_keys_project_id_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
  ]
);

// Workspace-wide LLM credentials for self-hosted signal runs. `config` holds the
// provider's non-secret fields; `secrets` is one AEAD blob ({nonce, value} hex,
// AAD = profile id) holding every credential value.
export const llmProfiles = pgTable(
  "llm_profiles",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    updatedAt: timestamp("updated_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    workspaceId: uuid("workspace_id").notNull(),
    name: text().notNull(),
    provider: text().notNull(),
    config: jsonb().default({}).notNull(),
    secrets: jsonb().notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.workspaceId],
      foreignColumns: [workspaces.id],
      name: "llm_profiles_workspace_id_fkey",
    }).onDelete("cascade"),
    unique("llm_profiles_workspace_id_name_key").on(table.workspaceId, table.name),
    // Redundant with the PK; lets `llm_feature_routes` FK on (workspace_id, id)
    // so a workspace route can only point at that workspace's own profile.
    unique("llm_profiles_workspace_id_id_key").on(table.workspaceId, table.id),
  ]
);

export const llmProfileModels = pgTable(
  "llm_profile_models",
  {
    profileId: uuid("profile_id").notNull(),
    name: text().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [
    primaryKey({ columns: [table.profileId, table.name], name: "llm_profile_models_pkey" }),
    foreignKey({
      columns: [table.profileId],
      foreignColumns: [llmProfiles.id],
      name: "llm_profile_models_profile_id_fkey",
    }).onDelete("cascade"),
  ]
);

// Which profile+model each server-side LLM feature (signals, SQL generation,
// agent, ...) runs on. `workspace_id IS NULL` rows are the global default and
// may only reference profiles in the Laminar system workspace
// (LLM_SYSTEM_WORKSPACE_ID). `feature_id` shares one string namespace with
// `app-server/src/llm/features.rs` and `frontend/lib/ai/features.ts`;
// `default` is the fallback for features without their own row.
export const llmFeatureRoutes = pgTable(
  "llm_feature_routes",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    updatedAt: timestamp("updated_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    workspaceId: uuid("workspace_id"),
    featureId: text("feature_id").notNull(),
    llmProfileId: uuid("llm_profile_id").notNull(),
    modelName: text("model_name").notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.workspaceId],
      foreignColumns: [workspaces.id],
      name: "llm_feature_routes_workspace_id_fkey",
    }).onDelete("cascade"),
    // MATCH SIMPLE: skipped for global (NULL workspace) rows, which the
    // app-server checks against the system workspace instead.
    foreignKey({
      columns: [table.workspaceId, table.llmProfileId],
      foreignColumns: [llmProfiles.workspaceId, llmProfiles.id],
      name: "llm_feature_routes_workspace_profile_fkey",
    }),
    // RESTRICT: a routed model cannot be removed from its profile (nor the
    // profile deleted) without re-pointing the route first.
    foreignKey({
      columns: [table.llmProfileId, table.modelName],
      foreignColumns: [llmProfileModels.profileId, llmProfileModels.name],
      name: "llm_feature_routes_profile_model_fkey",
    }).onDelete("restrict"),
    unique("llm_feature_routes_workspace_id_feature_id_key").on(table.workspaceId, table.featureId).nullsNotDistinct(),
  ]
);

export const userSubscriptionInfo = pgTable(
  "user_subscription_info",
  {
    userId: uuid("user_id").defaultRandom().primaryKey().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    stripeCustomerId: text("stripe_customer_id").notNull(),
    activated: boolean().default(false).notNull(),
  },
  (table) => [
    index("user_subscription_info_stripe_customer_id_idx").using(
      "btree",
      table.stripeCustomerId.asc().nullsLast().op("text_ops")
    ),
    foreignKey({
      columns: [table.userId],
      foreignColumns: [users.id],
      name: "user_subscription_info_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
  ]
);

export const sharedTraces = pgTable(
  "shared_traces",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    projectId: uuid("project_id").defaultRandom().notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "shared_traces_project_id_fkey",
    }).onDelete("cascade"),
  ]
);

export const workspaceDeployments = pgTable("workspace_deployments", {
  workspaceId: uuid("workspace_id").primaryKey().notNull(),
  mode: text().default("CLOUD").notNull(),
  privateKey: text("private_key").default("").notNull(),
  privateKeyNonce: text("private_key_nonce").default("").notNull(),
  publicKey: text("public_key").default("").notNull(),
  dataPlaneUrl: text("data_plane_url").default("").notNull(),
  dataPlaneUrlNonce: text("data_plane_url_nonce").default("").notNull(),
});

export const datasetExportJobs = pgTable(
  "dataset_export_jobs",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    datasetId: uuid("dataset_id").notNull(),
    projectId: uuid("project_id").notNull(),
    status: text().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.datasetId],
      foreignColumns: [datasets.id],
      name: "dataset_export_jobs_dataset_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "dataset_export_jobs_project_id_fkey",
    }).onDelete("cascade"),
    unique("dataset_export_jobs_project_dataset_key").on(table.datasetId, table.projectId),
  ]
);

export const customModelCosts = pgTable(
  "custom_model_costs",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    updatedAt: timestamp("updated_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    projectId: uuid("project_id").notNull(),
    provider: text().default("").notNull(),
    model: text().notNull(),
    costs: jsonb().default({}).notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "custom_model_costs_project_id_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
    unique("custom_model_costs_project_id_provider_model_unique").on(table.projectId, table.provider, table.model),
  ]
);

export const reports = pgTable(
  "reports",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    workspaceId: uuid("workspace_id").notNull(),
    type: text().notNull(),
    weekdays: integer().array().notNull(),
    hour: integer().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.workspaceId],
      foreignColumns: [workspaces.id],
      name: "reports_workspace_id_fkey",
    }).onDelete("cascade"),
  ]
);

export const reportProjects = pgTable(
  "report_projects",
  {
    reportId: uuid("report_id").notNull(),
    projectId: uuid("project_id").notNull(),
    enabled: boolean().default(true).notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.reportId],
      foreignColumns: [reports.id],
      name: "report_projects_report_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "report_projects_project_id_fkey",
    }).onDelete("cascade"),
    primaryKey({ columns: [table.reportId, table.projectId], name: "report_projects_pkey" }),
  ]
);

export const reportTargets = pgTable(
  "report_targets",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    workspaceId: uuid("workspace_id").notNull(),
    reportId: uuid("report_id").notNull(),
    type: text().notNull(),
    integrationId: uuid("integration_id"),
    channelId: text("channel_id"),
    channelName: text("channel_name"),
    email: text(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.reportId],
      foreignColumns: [reports.id],
      name: "report_targets_report_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.workspaceId],
      foreignColumns: [workspaces.id],
      name: "report_targets_workspace_id_fkey",
    }).onDelete("cascade"),
  ]
);

export const alerts = pgTable(
  "alerts",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    projectId: uuid("project_id").notNull(),
    name: text().notNull(),
    type: text().notNull(),
    sourceId: uuid("source_id").notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    metadata: jsonb().default({}).notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "alerts_project_id_fkey",
    }).onDelete("cascade"),
  ]
);

export const evaluations = pgTable(
  "evaluations",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    projectId: uuid("project_id").notNull(),
    name: text().notNull(),
    groupId: text("group_id").default("default").notNull(),
    metadata: jsonb(),
    hostedMetadata: jsonb("hosted_metadata"),
    datasetV2Id: text("dataset_v2_id"),
  },
  (table) => [
    index("evaluations_project_id_hash_idx").using("hash", table.projectId.asc().nullsLast().op("uuid_ops")),
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "evaluations_project_id_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
    pgPolicy("select_by_next_api_key", {
      as: "permissive",
      for: "select",
      to: ["anon", "authenticated"],
      using: sql`is_evaluation_id_accessible_for_api_key(api_key(), id)`,
    }),
  ]
);

export const membersOfWorkspaces = pgTable(
  "members_of_workspaces",
  {
    workspaceId: uuid("workspace_id").notNull(),
    userId: uuid("user_id").notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    id: uuid().defaultRandom().primaryKey().notNull(),
    memberRole: workspaceRole("member_role").default("owner").notNull(),
  },
  (table) => [
    index("members_of_workspaces_user_id_idx").using("btree", table.userId.asc().nullsLast().op("uuid_ops")),
    foreignKey({
      columns: [table.userId],
      foreignColumns: [users.id],
      name: "members_of_workspaces_user_id_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
    foreignKey({
      columns: [table.workspaceId],
      foreignColumns: [workspaces.id],
      name: "members_of_workspaces_workspace_id_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
    unique("members_of_workspaces_user_workspace_unique").on(table.workspaceId, table.userId),
  ]
);

export const slackBrokerInstances = pgTable(
  "slack_broker_instances",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    keyHash: text("key_hash").notNull(),
    label: text(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [unique("slack_broker_instances_key_hash_key").on(table.keyHash)]
);

export const instanceLicense = pgTable(
  "instance_license",
  {
    id: smallint().default(1).primaryKey().notNull(),
    trialStartedAt: timestamp("trial_started_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    licenseKey: text("license_key"),
    licenseKeyNonce: text("license_key_nonce"),
    updatedAt: timestamp("updated_at", { withTimezone: true, mode: "string" }),
    updatedBy: uuid("updated_by"),
  },
  () => [check("instance_license_singleton", sql`id = 1`)]
);

export const projectApiKeys = pgTable(
  "project_api_keys",
  {
    value: text().default("").notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    name: text(),
    projectId: uuid("project_id").notNull(),
    shorthand: text().default("").notNull(),
    hash: text().default("").notNull(),
    id: uuid().defaultRandom().primaryKey().notNull(),
    isIngestOnly: boolean("is_ingest_only").default(false).notNull(),
    userId: uuid("user_id"),
    expiresAt: timestamp("expires_at", { withTimezone: true, mode: "string" }),
    lastUsedAt: timestamp("last_used_at", { withTimezone: true, mode: "string" }),
  },
  (table) => [
    index("project_api_keys_hash_idx").using("hash", table.hash.asc().nullsLast().op("text_ops")),
    foreignKey({
      columns: [table.userId],
      foreignColumns: [users.id],
      name: "project_api_keys_user_id_fkey",
    }).onDelete("set null"),
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "public_project_api_keys_project_id_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
  ]
);

export const alertTargets = pgTable(
  "alert_targets",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    projectId: uuid("project_id").notNull(),
    alertId: uuid("alert_id").notNull(),
    type: text().notNull(),
    integrationId: uuid("integration_id"),
    channelId: text("channel_id"),
    channelName: text("channel_name"),
    email: text(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.alertId],
      foreignColumns: [alerts.id],
      name: "alert_targets_alert_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "alert_targets_project_id_fkey",
    }).onDelete("cascade"),
  ]
);

export const sqlTemplates = pgTable(
  "sql_templates",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    name: text().notNull(),
    projectId: uuid("project_id").notNull(),
    query: text().notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "sql_templates_project_id_fkey",
    }).onDelete("cascade"),
  ]
);

export const sessions = pgTable(
  "sessions",
  {
    id: text().primaryKey().notNull(),
    token: text().notNull(),
    expiresAt: timestamp("expires_at", { withTimezone: true, mode: "date" }).notNull(),
    ipAddress: text("ip_address"),
    userAgent: text("user_agent"),
    userId: uuid("user_id").notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "date" }).defaultNow().notNull(),
    updatedAt: timestamp("updated_at", { withTimezone: true, mode: "date" }).defaultNow().notNull(),
  },
  (table) => [
    index("sessions_user_id_idx").using("btree", table.userId.asc().nullsLast().op("uuid_ops")),
    foreignKey({
      columns: [table.userId],
      foreignColumns: [users.id],
      name: "sessions_user_id_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
    unique("sessions_token_key").on(table.token),
  ]
);

export const deviceCodes = pgTable(
  "device_codes",
  {
    id: text().primaryKey().notNull(),
    deviceCode: text("device_code").notNull(),
    userCode: text("user_code").notNull(),
    userId: uuid("user_id"),
    clientId: text("client_id"),
    scope: text(),
    metadata: text(),
    status: text().default("pending").notNull(),
    expiresAt: timestamp("expires_at", { withTimezone: true, mode: "date" }).notNull(),
    lastPolledAt: timestamp("last_polled_at", { withTimezone: true, mode: "date" }),
    pollingInterval: integer("polling_interval"),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "date" }).defaultNow().notNull(),
    updatedAt: timestamp("updated_at", { withTimezone: true, mode: "date" }).defaultNow().notNull(),
  },
  (table) => [
    index("device_codes_device_code_idx").using("btree", table.deviceCode.asc().nullsLast().op("text_ops")),
    index("device_codes_expires_at_idx").using("btree", table.expiresAt.asc().nullsLast().op("timestamptz_ops")),
    index("device_codes_user_code_idx").using("btree", table.userCode.asc().nullsLast().op("text_ops")),
    foreignKey({
      columns: [table.userId],
      foreignColumns: [users.id],
      name: "device_codes_user_id_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
    unique("device_codes_device_code_key").on(table.deviceCode),
    unique("device_codes_user_code_key").on(table.userCode),
  ]
);

export const alertFilters = pgTable(
  "alert_filters",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    alertId: uuid("alert_id").notNull(),
    projectId: uuid("project_id").notNull(),
    value: jsonb().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [
    index("alert_filters_alert_id_project_id_idx").using(
      "btree",
      table.alertId.asc().nullsLast().op("uuid_ops"),
      table.projectId.asc().nullsLast().op("uuid_ops")
    ),
    foreignKey({
      columns: [table.alertId],
      foreignColumns: [alerts.id],
      name: "alert_filters_alert_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "alert_filters_project_id_fkey",
    }).onDelete("cascade"),
  ]
);

export const eventClusterConfigs = pgTable(
  "event_cluster_configs",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    eventName: text("event_name").notNull(),
    valueTemplate: text("value_template").notNull(),
    projectId: uuid("project_id").notNull(),
    eventSource: text("event_source").notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "event_cluster_configs_project_id_fkey",
    }).onDelete("cascade"),
    unique("event_cluster_configs_project_id_event_name_source_key").on(
      table.eventName,
      table.projectId,
      table.eventSource
    ),
  ]
);

export const workspaceAddons = pgTable(
  "workspace_addons",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    workspaceId: uuid("workspace_id").notNull(),
    addonSlug: text("addon_slug").notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.workspaceId],
      foreignColumns: [workspaces.id],
      name: "workspace_addons_workspace_id_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
  ]
);

export const accounts = pgTable(
  "accounts",
  {
    id: text().primaryKey().notNull(),
    accountId: text("account_id").notNull(),
    providerId: text("provider_id").notNull(),
    userId: uuid("user_id").notNull(),
    accessToken: text("access_token"),
    refreshToken: text("refresh_token"),
    idToken: text("id_token"),
    accessTokenExpiresAt: timestamp("access_token_expires_at", { withTimezone: true, mode: "date" }),
    refreshTokenExpiresAt: timestamp("refresh_token_expires_at", { withTimezone: true, mode: "date" }),
    scope: text(),
    password: text(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "date" }).defaultNow().notNull(),
    updatedAt: timestamp("updated_at", { withTimezone: true, mode: "date" }).defaultNow().notNull(),
  },
  (table) => [
    index("accounts_user_id_idx").using("btree", table.userId.asc().nullsLast().op("uuid_ops")),
    foreignKey({
      columns: [table.userId],
      foreignColumns: [users.id],
      name: "accounts_user_id_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
  ]
);

export const signalJobs = pgTable(
  "signal_jobs",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    signalId: uuid("signal_id").notNull(),
    projectId: uuid("project_id").notNull(),
    totalTraces: integer("total_traces").default(0).notNull(),
    processedTraces: integer("processed_traces").default(0).notNull(),
    failedTraces: integer("failed_traces").default(0).notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    updatedAt: timestamp("updated_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    mode: smallint().default(0).notNull(),
  },
  (table) => [
    index("signal_jobs_project_id_idx").using("btree", table.projectId.asc().nullsLast().op("uuid_ops")),
    index("signal_jobs_signal_id_idx").using("btree", table.signalId.asc().nullsLast().op("uuid_ops")),
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "signal_jobs_project_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.signalId],
      foreignColumns: [signals.id],
      name: "signal_jobs_signal_id_fkey",
    }).onDelete("cascade"),
  ]
);

export const traceImports = pgTable(
  "trace_imports",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    projectId: uuid("project_id").notNull(),
    source: text().notNull(),
    status: text().default("discovering").notNull(),
    config: jsonb().default({}).notNull(),
    secretsNonce: text("secrets_nonce"),
    secretsValue: text("secrets_value"),
    startTime: timestamp("start_time", { withTimezone: true, mode: "string" }).notNull(),
    maxTraces: integer("max_traces").notNull(),
    totalTraces: integer("total_traces").default(0).notNull(),
    skippedTraces: integer("skipped_traces").default(0).notNull(),
    error: text(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    updatedAt: timestamp("updated_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    finishedAt: timestamp("finished_at", { withTimezone: true, mode: "string" }),
  },
  (table) => [
    index("trace_imports_project_id_idx").using("btree", table.projectId.asc().nullsLast().op("uuid_ops")),
    index("trace_imports_active_idx")
      .using("btree", table.status.asc().nullsLast().op("text_ops"))
      .where(sql`status IN ('discovering', 'copying')`),
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "trace_imports_project_id_fkey",
    }).onDelete("cascade"),
  ]
);

export const traceImportItems = pgTable(
  "trace_import_items",
  {
    importId: uuid("import_id").notNull(),
    projectId: uuid("project_id").notNull(),
    sourceTraceId: text("source_trace_id").notNull(),
    traceId: uuid("trace_id").notNull(),
    status: text().default("pending").notNull(),
    spanCount: integer("span_count").default(0).notNull(),
    startTime: timestamp("start_time", { withTimezone: true, mode: "string" }),
    error: text(),
    updatedAt: timestamp("updated_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [
    primaryKey({ columns: [table.importId, table.sourceTraceId], name: "trace_import_items_pkey" }),
    uniqueIndex("trace_import_items_project_trace_idx").using(
      "btree",
      table.projectId.asc().nullsLast().op("uuid_ops"),
      table.traceId.asc().nullsLast().op("uuid_ops")
    ).where(sql`status <> 'failed' OR start_time IS NOT NULL`),
    index("trace_import_items_in_flight_idx")
      .using("btree", table.status.asc().nullsLast().op("text_ops"), table.updatedAt.asc().nullsLast())
      .where(sql`status IN ('pending', 'copying')`),
    foreignKey({
      columns: [table.importId],
      foreignColumns: [traceImports.id],
      name: "trace_import_items_import_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "trace_import_items_project_id_fkey",
    }).onDelete("cascade"),
  ]
);

export const sqlAnalyses = pgTable(
  "sql_analyses",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    projectId: uuid("project_id").notNull(),
    query: text().notNull(),
    queryHash: text("query_hash").notNull(),
    status: text().default("running").notNull(),
    totalRuns: integer("total_runs").default(0).notNull(),
    doneRuns: integer("done_runs").default(0).notNull(),
    failedRuns: integer("failed_runs").default(0).notNull(),
    unanswerableRuns: integer("unanswerable_runs").default(0).notNull(),
    deadline: timestamp({ withTimezone: true, mode: "string" }).notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    updatedAt: timestamp("updated_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    finishedAt: timestamp("finished_at", { withTimezone: true, mode: "string" }),
  },
  (table) => [
    index("sql_analyses_project_id_query_hash_idx").using(
      "btree",
      table.projectId.asc().nullsLast().op("uuid_ops"),
      table.queryHash.asc().nullsLast().op("text_ops")
    ),
    index("sql_analyses_project_id_created_at_idx").using(
      "btree",
      table.projectId.asc().nullsLast().op("uuid_ops"),
      table.createdAt.desc().nullsFirst().op("timestamptz_ops")
    ),
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "sql_analyses_project_id_fkey",
    }).onDelete("cascade"),
  ]
);

export const sqlAnalysisRuns = pgTable(
  "sql_analysis_runs",
  {
    analysisId: uuid("analysis_id").notNull(),
    runId: uuid("run_id").notNull(),
    outcome: text().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [
    primaryKey({ columns: [table.analysisId, table.runId], name: "sql_analysis_runs_pkey" }),
    foreignKey({
      columns: [table.analysisId],
      foreignColumns: [sqlAnalyses.id],
      name: "sql_analysis_runs_analysis_id_fkey",
    }).onDelete("cascade"),
  ]
);

export const playgrounds = pgTable(
  "playgrounds",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    name: text().notNull(),
    projectId: uuid("project_id").notNull(),
    promptMessages: jsonb("prompt_messages")
      .default([{ role: "user", content: "" }])
      .notNull(),
    modelId: text("model_id").default("").notNull(),
    outputSchema: text("output_schema"),
    maxTokens: integer("max_tokens").default(1024),
    temperature: real().default(sql`'1'`),
    providerOptions: jsonb("provider_options").default({}),
    toolChoice: jsonb("tool_choice").default("none"),
    tools: jsonb().default({}),
    llmProfileId: uuid("llm_profile_id"),
    llmModel: text("llm_model"),
  },
  (table) => [
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "playgrounds_project_id_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
    // SET NULL: a playground outlives its model; the user just picks another one.
    foreignKey({
      columns: [table.llmProfileId, table.llmModel],
      foreignColumns: [llmProfileModels.profileId, llmProfileModels.name],
      name: "playgrounds_llm_profile_model_fkey",
    }).onDelete("set null"),
    check("playgrounds_llm_profile_pair_check", sql`(llm_profile_id IS NULL) = (llm_model IS NULL)`),
  ]
);

export const eventDefinitions = pgTable(
  "event_definitions",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    name: text().notNull(),
    prompt: text(),
    projectId: uuid("project_id").notNull(),
    isSemantic: boolean("is_semantic").default(false).notNull(),
    structuredOutput: jsonb("structured_output"),
  },
  (table) => [
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "event_definitions_project_id_fkey",
    }).onDelete("cascade"),
    unique("event_definitions_project_id_name_key").on(table.name, table.projectId),
  ]
);

export const subscriptionTiers = pgTable("subscription_tiers", {
  // You can use { mode: "bigint" } if numbers are exceeding js number limitations
  id: bigint({ mode: "number" }).primaryKey().generatedByDefaultAsIdentity({
    name: "subscription_tiers_id_seq",
    startWith: 1,
    increment: 1,
    minValue: 1,
    maxValue: 9223372036854775807,
    cache: 1,
  }),
  createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  name: text().notNull(),
  // You can use { mode: "bigint" } if numbers are exceeding js number limitations
  logRetentionDays: bigint("log_retention_days", { mode: "number" }).notNull(),
  stripeProductId: text("stripe_product_id").default("").notNull(),
  // You can use { mode: "bigint" } if numbers are exceeding js number limitations
  bytesIngested: bigint("bytes_ingested", { mode: "number" })
    .default(sql`'0'`)
    .notNull(),
  extraBytePrice: doublePrecision("extra_byte_price")
    .default(sql`'0'`)
    .notNull(),
  // You can use { mode: "bigint" } if numbers are exceeding js number limitations
  signalRuns: bigint("signal_runs", { mode: "number" }).notNull(),
  extraSignalRunPrice: doublePrecision("extra_signal_run_price").default(0).notNull(),
  // You can use { mode: "bigint" } if numbers are exceeding js number limitations
  signalStepsProcessed: bigint("signal_steps_processed", { mode: "number" }).default(0).notNull(),
  extraSignalStepPrice: doublePrecision("extra_signal_step_price").default(0).notNull(),
  // You can use { mode: "bigint" } if numbers are exceeding js number limitations
  signalCostIncludedMicroUsd: bigint("signal_cost_included_micro_usd", { mode: "number" }).default(0).notNull(),
});

export const dashboards = pgTable(
  "dashboards",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    name: text().notNull(),
    projectId: uuid("project_id").notNull(),
  },
  (table) => [
    index("dashboards_project_id_idx").using("btree", table.projectId.asc().nullsLast().op("uuid_ops")),
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "dashboards_project_id_fkey",
    }).onDelete("cascade"),
  ]
);

export const dashboardCharts = pgTable(
  "dashboard_charts",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    name: text().notNull(),
    query: text().notNull(),
    settings: jsonb().notNull(),
    projectId: uuid("project_id").notNull(),
    dashboardId: uuid("dashboard_id").notNull(),
  },
  (table) => [
    index("dashboard_charts_dashboard_id_idx").using("btree", table.dashboardId.asc().nullsLast().op("uuid_ops")),
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "dashboard_charts_project_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.dashboardId],
      foreignColumns: [dashboards.id],
      name: "dashboard_charts_dashboard_id_fkey",
    }).onDelete("cascade"),
  ]
);

export const verifications = pgTable("verifications", {
  id: text().primaryKey().notNull(),
  identifier: text().notNull(),
  value: text().notNull(),
  expiresAt: timestamp("expires_at", { withTimezone: true, mode: "date" }).notNull(),
  createdAt: timestamp("created_at", { withTimezone: true, mode: "date" }).defaultNow().notNull(),
  updatedAt: timestamp("updated_at", { withTimezone: true, mode: "date" }).defaultNow().notNull(),
});

export const sharedPayloads = pgTable(
  "shared_payloads",
  {
    payloadId: uuid("payload_id").defaultRandom().primaryKey().notNull(),
    projectId: uuid("project_id").defaultRandom().notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "shared_payloads_project_id_fkey",
    }).onDelete("cascade"),
  ]
);

export const jwks = pgTable("jwks", {
  id: text().primaryKey().notNull(),
  publicKey: text("public_key").notNull(),
  privateKey: text("private_key").notNull(),
  createdAt: timestamp("created_at", { withTimezone: true, mode: "date" }).defaultNow().notNull(),
  expiresAt: timestamp("expires_at", { withTimezone: true, mode: "date" }),
  alg: text(),
  crv: text(),
});

export const ssoProviders = pgTable(
  "sso_providers",
  {
    id: text().primaryKey().notNull(),
    issuer: text().notNull(),
    oidcConfig: text("oidc_config"),
    samlConfig: text("saml_config"),
    userId: uuid("user_id"),
    providerId: text("provider_id").notNull(),
    organizationId: text("organization_id"),
    domain: text().notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.userId],
      foreignColumns: [users.id],
      name: "sso_providers_user_id_fkey",
    }).onDelete("cascade"),
    unique("sso_providers_provider_id_key").on(table.providerId),
  ]
);

export const scimConnectionBindings = pgTable(
  "scim_connection_bindings",
  {
    id: text().primaryKey().notNull(),
    connectionId: text("connection_id").notNull(),
    connectionKey: text("connection_key").notNull(),
    provisioningDomainId: text("provisioning_domain_id").notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "date" }).notNull(),
    decommissionedAt: timestamp("decommissioned_at", { withTimezone: true, mode: "date" }),
    decommissionStatus: text("decommission_status").default("active").notNull(),
    decommissionCursorUserId: text("decommission_cursor_user_id"),
    decommissionReconciledUserCount: integer("decommission_reconciled_user_count").default(0).notNull(),
    decommissionBatchCount: integer("decommission_batch_count").default(0).notNull(),
    decommissionRevision: integer("decommission_revision").default(0).notNull(),
    decommissionCompletedAt: timestamp("decommission_completed_at", { withTimezone: true, mode: "date" }),
    decommissionLeaseId: text("decommission_lease_id"),
    decommissionLeaseExpiresAt: timestamp("decommission_lease_expires_at", { withTimezone: true, mode: "date" }),
  },
  (table) => [
    index("scim_connection_bindings_connection_id_idx").using("btree", table.connectionId.asc().nullsLast()),
    unique("scim_connection_bindings_connection_key_key").on(table.connectionKey),
  ]
);

export const scimIdentityTombstones = pgTable(
  "scim_identity_tombstones",
  {
    id: text().primaryKey().notNull(),
    connectionId: text("connection_id").notNull(),
    provisioningDomainId: text("provisioning_domain_id").notNull(),
    externalId: text("external_id").notNull(),
    externalIdKey: text("external_id_key").notNull(),
    userId: uuid("user_id").notNull(),
    profile: text().notNull(),
    deletedAt: timestamp("deleted_at", { withTimezone: true, mode: "date" }).notNull(),
  },
  (table) => [
    index("scim_identity_tombstones_connection_id_idx").using("btree", table.connectionId.asc().nullsLast()),
    index("scim_identity_tombstones_provisioning_domain_id_idx").using(
      "btree",
      table.provisioningDomainId.asc().nullsLast()
    ),
    index("scim_identity_tombstones_user_id_idx").using("btree", table.userId.asc().nullsLast()),
    foreignKey({
      columns: [table.userId],
      foreignColumns: [users.id],
      name: "scim_identity_tombstones_user_id_fkey",
    }).onDelete("cascade"),
    unique("scim_identity_tombstones_external_id_key_key").on(table.externalIdKey),
  ]
);

export const scimSubjects = pgTable(
  "scim_subjects",
  {
    id: text().primaryKey().notNull(),
    userId: uuid("user_id").notNull(),
    profileSourceId: text("profile_source_id"),
    revision: integer().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "date" }).notNull(),
    updatedAt: timestamp("updated_at", { withTimezone: true, mode: "date" }).notNull(),
  },
  (table) => [
    index("scim_subjects_profile_source_id_idx").using("btree", table.profileSourceId.asc().nullsLast()),
    foreignKey({
      columns: [table.userId],
      foreignColumns: [users.id],
      name: "scim_subjects_user_id_fkey",
    }).onDelete("cascade"),
    unique("scim_subjects_user_id_key").on(table.userId),
  ]
);

export const scimUsers = pgTable(
  "scim_users",
  {
    id: text().primaryKey().notNull(),
    connectionId: text("connection_id").notNull(),
    provisioningDomainId: text("provisioning_domain_id").notNull(),
    userId: uuid("user_id").notNull(),
    connectionUserKey: text("connection_user_key").notNull(),
    userName: text("user_name").notNull(),
    userNameKey: text("user_name_key").notNull(),
    primaryEmail: text("primary_email").notNull(),
    workEmailValueIndex: text("work_email_value_index").notNull(),
    emailValueIndex: text("email_value_index").notNull(),
    displayName: text("display_name").notNull(),
    formattedName: text("formatted_name").notNull(),
    givenName: text("given_name"),
    familyName: text("family_name"),
    serializedEmails: text("serialized_emails").notNull(),
    serializedAttributes: text("serialized_attributes"),
    externalId: text("external_id"),
    externalIdKey: text("external_id_key"),
    active: boolean().notNull(),
    orderKey: text("order_key").notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "date" }).notNull(),
    updatedAt: timestamp("updated_at", { withTimezone: true, mode: "date" }).notNull(),
  },
  (table) => [
    index("scim_users_connection_id_idx").using("btree", table.connectionId.asc().nullsLast()),
    index("scim_users_provisioning_domain_id_idx").using("btree", table.provisioningDomainId.asc().nullsLast()),
    index("scim_users_user_id_idx").using("btree", table.userId.asc().nullsLast()),
    foreignKey({
      columns: [table.userId],
      foreignColumns: [users.id],
      name: "scim_users_user_id_fkey",
    }).onDelete("cascade"),
    unique("scim_users_connection_user_key_key").on(table.connectionUserKey),
    unique("scim_users_user_name_key_key").on(table.userNameKey),
    unique("scim_users_external_id_key_key").on(table.externalIdKey),
    unique("scim_users_order_key_key").on(table.orderKey),
  ]
);

export const scimProjectionGrants = pgTable(
  "scim_projection_grants",
  {
    id: text().primaryKey().notNull(),
    connectionId: text("connection_id").notNull(),
    provisioningDomainId: text("provisioning_domain_id").notNull(),
    scimUserId: text("scim_user_id").notNull(),
    userId: uuid("user_id").notNull(),
    sourceKind: text("source_kind").notNull(),
    sourceId: text("source_id").notNull(),
    sourceValue: text("source_value"),
    role: text().notNull(),
    grantKey: text("grant_key").notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "date" }).notNull(),
    updatedAt: timestamp("updated_at", { withTimezone: true, mode: "date" }).notNull(),
  },
  (table) => [
    index("scim_projection_grants_connection_id_idx").using("btree", table.connectionId.asc().nullsLast()),
    index("scim_projection_grants_provisioning_domain_id_idx").using(
      "btree",
      table.provisioningDomainId.asc().nullsLast()
    ),
    index("scim_projection_grants_scim_user_id_idx").using("btree", table.scimUserId.asc().nullsLast()),
    index("scim_projection_grants_user_id_idx").using("btree", table.userId.asc().nullsLast()),
    foreignKey({
      columns: [table.scimUserId],
      foreignColumns: [scimUsers.id],
      name: "scim_projection_grants_scim_user_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.userId],
      foreignColumns: [users.id],
      name: "scim_projection_grants_user_id_fkey",
    }).onDelete("cascade"),
    unique("scim_projection_grants_grant_key_key").on(table.grantKey),
  ]
);

export const scimGroups = pgTable(
  "scim_groups",
  {
    id: text().primaryKey().notNull(),
    connectionId: text("connection_id").notNull(),
    provisioningDomainId: text("provisioning_domain_id").notNull(),
    revision: integer().default(0).notNull(),
    displayName: text("display_name").notNull(),
    displayNameKey: text("display_name_key").notNull(),
    externalId: text("external_id"),
    externalIdKey: text("external_id_key"),
    orderKey: text("order_key").notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "date" }).notNull(),
    updatedAt: timestamp("updated_at", { withTimezone: true, mode: "date" }).notNull(),
  },
  (table) => [
    index("scim_groups_connection_id_idx").using("btree", table.connectionId.asc().nullsLast()),
    index("scim_groups_provisioning_domain_id_idx").using("btree", table.provisioningDomainId.asc().nullsLast()),
    unique("scim_groups_display_name_key_key").on(table.displayNameKey),
    unique("scim_groups_external_id_key_key").on(table.externalIdKey),
    unique("scim_groups_order_key_key").on(table.orderKey),
  ]
);

export const scimGroupMembers = pgTable(
  "scim_group_members",
  {
    id: text().primaryKey().notNull(),
    connectionId: text("connection_id").notNull(),
    groupId: text("group_id").notNull(),
    scimUserId: text("scim_user_id").notNull(),
    membershipKey: text("membership_key").notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "date" }).notNull(),
  },
  (table) => [
    index("scim_group_members_connection_id_idx").using("btree", table.connectionId.asc().nullsLast()),
    index("scim_group_members_group_id_idx").using("btree", table.groupId.asc().nullsLast()),
    index("scim_group_members_scim_user_id_idx").using("btree", table.scimUserId.asc().nullsLast()),
    foreignKey({
      columns: [table.groupId],
      foreignColumns: [scimGroups.id],
      name: "scim_group_members_group_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.scimUserId],
      foreignColumns: [scimUsers.id],
      name: "scim_group_members_scim_user_id_fkey",
    }).onDelete("cascade"),
    unique("scim_group_members_membership_key_key").on(table.membershipKey),
  ]
);

export const oauthClients = pgTable(
  "oauth_clients",
  {
    id: text().primaryKey().notNull(),
    clientId: text("client_id").notNull(),
    clientSecret: text("client_secret"),
    clientDiscoveryId: text("client_discovery_id"),
    disabled: boolean().default(false),
    skipConsent: boolean("skip_consent"),
    enableEndSession: boolean("enable_end_session"),
    subjectType: text("subject_type"),
    scopes: text().array(),
    clientCredentialsScopes: text("client_credentials_scopes").array().default([]),
    userId: uuid("user_id"),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "date" }),
    updatedAt: timestamp("updated_at", { withTimezone: true, mode: "date" }),
    name: text(),
    uri: text(),
    icon: text(),
    contacts: text().array(),
    tos: text(),
    policy: text(),
    softwareId: text("software_id"),
    softwareVersion: text("software_version"),
    softwareStatement: text("software_statement"),
    redirectUris: text("redirect_uris").array().notNull(),
    postLogoutRedirectUris: text("post_logout_redirect_uris").array(),
    backchannelLogoutUri: text("backchannel_logout_uri"),
    backchannelLogoutSessionRequired: boolean("backchannel_logout_session_required"),
    tokenEndpointAuthMethod: text("token_endpoint_auth_method"),
    applicationType: text("application_type"),
    jwks: text(),
    jwksUri: text("jwks_uri"),
    grantTypes: text("grant_types").array(),
    responseTypes: text("response_types").array(),
    requirePKCE: boolean("require_pkce"),
    dpopBoundAccessTokens: boolean("dpop_bound_access_tokens").default(false),
    referenceId: text("reference_id"),
    metadata: jsonb(),
  },
  (table) => [
    index("oauth_clients_user_id_idx").using("btree", table.userId.asc().nullsLast()),
    foreignKey({
      columns: [table.userId],
      foreignColumns: [users.id],
      name: "oauth_clients_user_id_fkey",
    }).onDelete("cascade"),
    unique("oauth_clients_client_id_key").on(table.clientId),
  ]
);

export const oauthResources = pgTable(
  "oauth_resources",
  {
    id: text().primaryKey().notNull(),
    identifier: text().notNull(),
    name: text().notNull(),
    accessTokenTtl: integer("access_token_ttl"),
    refreshTokenTtl: integer("refresh_token_ttl"),
    signingAlgorithm: text("signing_algorithm"),
    signingKeyId: text("signing_key_id"),
    allowedScopes: text("allowed_scopes").array(),
    customClaims: jsonb("custom_claims"),
    dpopBoundAccessTokensRequired: boolean("dpop_bound_access_tokens_required").default(false),
    disabled: boolean().default(false),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "date" }),
    updatedAt: timestamp("updated_at", { withTimezone: true, mode: "date" }),
    policyVersion: integer("policy_version").default(1),
    metadata: jsonb(),
  },
  (table) => [unique("oauth_resources_identifier_key").on(table.identifier)]
);

export const oauthClientResources = pgTable(
  "oauth_client_resources",
  {
    id: text().primaryKey().notNull(),
    clientId: text("client_id").notNull(),
    resourceId: text("resource_id").notNull(),
    metadata: jsonb(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "date" }),
  },
  (table) => [
    uniqueIndex("oauth_client_resources_client_id_resource_id_idx").using(
      "btree",
      table.clientId.asc().nullsLast(),
      table.resourceId.asc().nullsLast()
    ),
    index("oauth_client_resources_resource_id_idx").using("btree", table.resourceId.asc().nullsLast()),
    foreignKey({
      columns: [table.clientId],
      foreignColumns: [oauthClients.clientId],
      name: "oauth_client_resources_client_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.resourceId],
      foreignColumns: [oauthResources.identifier],
      name: "oauth_client_resources_resource_id_fkey",
    }).onDelete("cascade"),
  ]
);

export const oauthRefreshTokens = pgTable(
  "oauth_refresh_tokens",
  {
    id: text().primaryKey().notNull(),
    token: text().notNull(),
    clientId: text("client_id").notNull(),
    sessionId: text("session_id"),
    userId: uuid("user_id").notNull(),
    referenceId: text("reference_id"),
    authorizationCodeId: text("authorization_code_id"),
    resources: text().array(),
    requestedUserInfoClaims: text("requested_user_info_claims").array(),
    expiresAt: timestamp("expires_at", { withTimezone: true, mode: "date" }),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "date" }),
    revoked: timestamp({ withTimezone: true, mode: "date" }),
    rotatedAt: timestamp("rotated_at", { withTimezone: true, mode: "date" }),
    rotationReplayResponse: text("rotation_replay_response"),
    rotationReplayExpiresAt: timestamp("rotation_replay_expires_at", { withTimezone: true, mode: "date" }),
    authTime: timestamp("auth_time", { withTimezone: true, mode: "date" }),
    confirmation: jsonb(),
    scopes: text().array().notNull(),
  },
  (table) => [
    index("oauth_refresh_tokens_client_id_idx").using("btree", table.clientId.asc().nullsLast()),
    index("oauth_refresh_tokens_session_id_idx").using("btree", table.sessionId.asc().nullsLast()),
    index("oauth_refresh_tokens_user_id_idx").using("btree", table.userId.asc().nullsLast()),
    index("oauth_refresh_tokens_authorization_code_id_idx").using("btree", table.authorizationCodeId.asc().nullsLast()),
    foreignKey({
      columns: [table.clientId],
      foreignColumns: [oauthClients.clientId],
      name: "oauth_refresh_tokens_client_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.sessionId],
      foreignColumns: [sessions.id],
      name: "oauth_refresh_tokens_session_id_fkey",
    }).onDelete("set null"),
    foreignKey({
      columns: [table.userId],
      foreignColumns: [users.id],
      name: "oauth_refresh_tokens_user_id_fkey",
    }).onDelete("cascade"),
    unique("oauth_refresh_tokens_token_key").on(table.token),
  ]
);

export const oauthAccessTokens = pgTable(
  "oauth_access_tokens",
  {
    id: text().primaryKey().notNull(),
    token: text(),
    clientId: text("client_id").notNull(),
    sessionId: text("session_id"),
    userId: uuid("user_id"),
    referenceId: text("reference_id"),
    authorizationCodeId: text("authorization_code_id"),
    resources: text().array(),
    requestedUserInfoClaims: text("requested_user_info_claims").array(),
    refreshId: text("refresh_id"),
    expiresAt: timestamp("expires_at", { withTimezone: true, mode: "date" }),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "date" }),
    revoked: timestamp({ withTimezone: true, mode: "date" }),
    confirmation: jsonb(),
    scopes: text().array().notNull(),
  },
  (table) => [
    index("oauth_access_tokens_client_id_idx").using("btree", table.clientId.asc().nullsLast()),
    index("oauth_access_tokens_session_id_idx").using("btree", table.sessionId.asc().nullsLast()),
    index("oauth_access_tokens_user_id_idx").using("btree", table.userId.asc().nullsLast()),
    index("oauth_access_tokens_authorization_code_id_idx").using("btree", table.authorizationCodeId.asc().nullsLast()),
    index("oauth_access_tokens_refresh_id_idx").using("btree", table.refreshId.asc().nullsLast()),
    foreignKey({
      columns: [table.clientId],
      foreignColumns: [oauthClients.clientId],
      name: "oauth_access_tokens_client_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.sessionId],
      foreignColumns: [sessions.id],
      name: "oauth_access_tokens_session_id_fkey",
    }).onDelete("set null"),
    foreignKey({
      columns: [table.userId],
      foreignColumns: [users.id],
      name: "oauth_access_tokens_user_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.refreshId],
      foreignColumns: [oauthRefreshTokens.id],
      name: "oauth_access_tokens_refresh_id_fkey",
    }).onDelete("cascade"),
    unique("oauth_access_tokens_token_key").on(table.token),
  ]
);

export const oauthConsents = pgTable(
  "oauth_consents",
  {
    id: text().primaryKey().notNull(),
    clientId: text("client_id").notNull(),
    userId: uuid("user_id"),
    referenceId: text("reference_id"),
    resources: text().array(),
    requestedUserInfoClaims: text("requested_user_info_claims").array(),
    scopes: text().array().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "date" }),
    updatedAt: timestamp("updated_at", { withTimezone: true, mode: "date" }),
  },
  (table) => [
    index("oauth_consents_client_id_idx").using("btree", table.clientId.asc().nullsLast()),
    index("oauth_consents_user_id_idx").using("btree", table.userId.asc().nullsLast()),
    foreignKey({
      columns: [table.clientId],
      foreignColumns: [oauthClients.clientId],
      name: "oauth_consents_client_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.userId],
      foreignColumns: [users.id],
      name: "oauth_consents_user_id_fkey",
    }).onDelete("cascade"),
  ]
);

export const oauthClientAssertions = pgTable("oauth_client_assertions", {
  id: text().primaryKey().notNull(),
  expiresAt: timestamp("expires_at", { withTimezone: true, mode: "date" }).notNull(),
});

export const debuggerSessions = pgTable(
  "debugger_sessions",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    projectId: uuid("project_id").notNull(),
    name: text(),
  },
  (table) => [
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "debugger_sessions_project_id_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
  ]
);

export const debuggerSessionBlocks = pgTable(
  "debugger_session_blocks",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    projectId: uuid("project_id").notNull(),
    sessionId: uuid("session_id").notNull(),
    type: text().notNull(),
    content: jsonb()
      .default(sql`'{}'::jsonb`)
      .notNull(),
  },
  (table) => [
    index("debugger_session_blocks_session_id_idx").using("btree", table.sessionId.asc().nullsLast().op("uuid_ops")),
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "debugger_session_blocks_project_id_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
    foreignKey({
      columns: [table.sessionId],
      foreignColumns: [debuggerSessions.id],
      name: "debugger_session_blocks_session_id_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
  ]
);

export const workspaceUsage = pgTable(
  "workspace_usage",
  {
    workspaceId: uuid("workspace_id").defaultRandom().primaryKey().notNull(),
    // You can use { mode: "bigint" } if numbers are exceeding js number limitations
    bytes: bigint({ mode: "number" }).default(0).notNull(),
    // You can use { mode: "bigint" } if numbers are exceeding js number limitations
    signalRuns: bigint("signal_runs", { mode: "number" }).default(0).notNull(),
    lastReportedDate: timestamp("last_reported_date", { withTimezone: true, mode: "string" })
      .default(sql`date_trunc('day'::text, now())`)
      .notNull(),
    // You can use { mode: "bigint" } if numbers are exceeding js number limitations
    signalSteps: bigint("signal_steps", { mode: "number" }).default(0).notNull(),
    signalCost: doublePrecision("signal_cost").default(0).notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.workspaceId],
      foreignColumns: [workspaces.id],
      name: "workspace_usage_workspace_id_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
  ]
);

export const signalTriggers = pgTable(
  "signal_triggers",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    projectId: uuid("project_id").notNull(),
    value: jsonb().notNull(),
    filters: jsonb().default([]).notNull(),
    signalId: uuid("signal_id").notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    mode: smallint().default(0).notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "signal_triggers_project_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.signalId],
      foreignColumns: [signals.id],
      name: "signal_triggers_signal_id_fkey",
    }).onDelete("cascade"),
  ]
);

// Maps a Slack channel to the Laminar project an inbound @mention should route to. Set by an admin
// in workspace integration settings; the app-server resolves it on each app_mention event.
export const slackChannelProjects = pgTable(
  "slack_channel_projects",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    workspaceId: uuid("workspace_id").notNull(),
    // Slack channel id (e.g. "C0ABCDE12"); the conversations.list value, not the display name.
    channelId: text("channel_id").notNull(),
    // Cached display name for the settings UI; the channel id is the source of truth for routing.
    channelName: text("channel_name"),
    projectId: uuid("project_id").notNull(),
    integrationId: uuid("integration_id").notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.workspaceId],
      foreignColumns: [workspaces.id],
      name: "slack_channel_projects_workspace_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "slack_channel_projects_project_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.integrationId],
      foreignColumns: [slackIntegrations.id],
      name: "slack_channel_projects_integration_id_fkey",
    }).onDelete("cascade"),
    // One project per channel within a workspace; lets a binding be upserted by (workspace, channel).
    uniqueIndex("slack_channel_projects_workspace_channel_idx").on(table.workspaceId, table.channelId),
    // A Slack channel routes to at most one project across the whole instance, so an inbound @mention
    // never resolves to >1 binding (the app-server router relies on this).
    uniqueIndex("slack_channel_projects_channel_id_idx").on(table.channelId),
  ]
);

export const tableViews = pgTable(
  "table_views",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    projectId: uuid("project_id").notNull(),
    resource: text().notNull(),
    name: text().notNull(),
    config: jsonb().default({}).notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    updatedAt: timestamp("updated_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [
    uniqueIndex("table_views_project_id_resource_name_idx").using(
      "btree",
      table.projectId.asc().nullsLast().op("text_ops"),
      table.resource.asc().nullsLast().op("text_ops"),
      table.name.asc().nullsLast().op("text_ops")
    ),
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "table_views_project_id_fkey",
    }).onDelete("cascade"),
  ]
);

export const notificationReads = pgTable(
  "notification_reads",
  {
    projectId: uuid("project_id").notNull(),
    userId: uuid("user_id").notNull(),
    notificationId: uuid("notification_id").notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "notification_reads_project_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.userId],
      foreignColumns: [users.id],
      name: "notification_reads_user_id_fkey",
    }).onDelete("cascade"),
    primaryKey({ columns: [table.projectId, table.userId, table.notificationId], name: "notification_reads_pkey" }),
  ]
);

export const tagClasses = pgTable(
  "tag_classes",
  {
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    name: text().notNull(),
    projectId: uuid("project_id").notNull(),
    description: text(),
    color: text().default("rgb(190, 194, 200)").notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "tag_classes_project_id_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
    primaryKey({ columns: [table.name, table.projectId], name: "tag_classes_pkey" }),
    unique("tag_classes_name_project_id_unique").on(table.name, table.projectId),
  ]
);

export const traces = pgTable(
  "traces",
  {
    id: uuid().defaultRandom().notNull(),
    sessionId: text("session_id"),
    metadata: jsonb(),
    projectId: uuid("project_id").notNull(),
    endTime: timestamp("end_time", { withTimezone: true, mode: "string" }),
    startTime: timestamp("start_time", { withTimezone: true, mode: "string" }),
    // You can use { mode: "bigint" } if numbers are exceeding js number limitations
    totalTokenCount: bigint("total_token_count", { mode: "number" })
      .default(sql`'0'`)
      .notNull(),
    cost: doublePrecision()
      .default(sql`'0'`)
      .notNull(),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    // You can use { mode: "bigint" } if numbers are exceeding js number limitations
    inputTokenCount: bigint("input_token_count", { mode: "number" })
      .default(sql`'0'`)
      .notNull(),
    // You can use { mode: "bigint" } if numbers are exceeding js number limitations
    outputTokenCount: bigint("output_token_count", { mode: "number" })
      .default(sql`'0'`)
      .notNull(),
    inputCost: doublePrecision("input_cost")
      .default(sql`'0'`)
      .notNull(),
    outputCost: doublePrecision("output_cost")
      .default(sql`'0'`)
      .notNull(),
    hasBrowserSession: boolean("has_browser_session"),
    topSpanId: uuid("top_span_id"),
    agentSessionId: uuid("agent_session_id"),
    visibility: text().default(""),
    status: text(),
    userId: text("user_id"),
    tags: text().array(),
    // You can use { mode: "bigint" } if numbers are exceeding js number limitations
    numSpans: bigint("num_spans", { mode: "number" }),
    topSpanName: text("top_span_name"),
    topSpanType: smallint("top_span_type"),
    traceType: traceType("trace_type"),
    type: smallint(),
    spanNames: jsonb("span_names"),
    rootSpanInput: text("root_span_input"),
    rootSpanOutput: text("root_span_output"),
    // You can use { mode: "bigint" } if numbers are exceeding js number limitations
    cacheReadInputTokens: bigint("cache_read_input_tokens", { mode: "number" }),
    // You can use { mode: "bigint" } if numbers are exceeding js number limitations
    cacheCreationInputTokens: bigint("cache_creation_input_tokens", { mode: "number" }),
    // You can use { mode: "bigint" } if numbers are exceeding js number limitations
    reasoningTokens: bigint("reasoning_tokens", { mode: "number" }),
  },
  (table) => [
    index("traces_project_id_idx").using("btree", table.projectId.asc().nullsLast().op("uuid_ops")),
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "new_traces_project_id_fkey",
    })
      .onUpdate("cascade")
      .onDelete("cascade"),
    primaryKey({ columns: [table.id, table.projectId], name: "traces_pkey_constraint" }),
    pgPolicy("select_by_next_api_key", {
      as: "permissive",
      for: "select",
      to: ["anon", "authenticated"],
      using: sql`is_project_id_accessible_for_api_key(api_key(), project_id)`,
    }),
  ]
);

// A Laminar Agent sandbox: a Modal VM while running, its last filesystem snapshot while stopped. Project-wide, so
// any of the project's sessions can open it.
export const agentSandboxes = pgTable(
  "agent_sandboxes",
  {
    id: uuid().defaultRandom().primaryKey().notNull(),
    projectId: uuid("project_id").notNull(),
    // Null while stopped.
    extSandboxId: text("ext_sandbox_id"),
    // Modal's hard lifetime of the running VM; null while stopped.
    expiresAt: timestamp("expires_at", { withTimezone: true, mode: "string" }),
    lastActiveAt: timestamp("last_active_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    extSnapshotId: text("ext_snapshot_id"),
    extSnapshotExpiresAt: timestamp("ext_snapshot_expires_at", { withTimezone: true, mode: "string" }),
    // Whether other chats can list and open it. False for sandboxes opened by surfaces without secrets (report): they
    // read untrusted input, so they must stay reachable only from their own session.
    openableById: boolean("openable_by_id").default(true).notNull(),
    // The running VM's LMNR_PROJECT_API_KEY, revoked when it stops.
    apiKeyId: uuid("api_key_id"),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    updatedAt: timestamp("updated_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "agent_sandboxes_project_id_fkey",
    }).onDelete("cascade"),
    index("agent_sandboxes_project_id_idx").on(table.projectId, table.lastActiveAt.desc()),
    uniqueIndex("agent_sandboxes_ext_sandbox_id_key").on(table.extSandboxId),
  ]
);

export const agentSessions = pgTable(
  "agent_sessions",
  {
    id: uuid().primaryKey().notNull(),
    projectId: uuid("project_id").notNull(),
    userId: uuid("user_id"),
    source: text().default("ui").notNull(),
    name: text(),
    nextId: bigint("next_id", { mode: "number" }).default(2).notNull(),
    nextSeq: bigint("next_seq", { mode: "number" }).default(1).notNull(),
    // The sandbox the session's tools work in; open_sandbox switches it.
    sandboxId: uuid("sandbox_id"),
    createdAt: timestamp("created_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
    updatedAt: timestamp("updated_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [
    index("agent_sessions_project_user_updated_idx").on(table.projectId, table.userId, table.updatedAt.desc()),
    // Target of the records' (session_id, project_id) FK, so their project_id always matches the session's.
    unique("agent_sessions_id_project_id_key").on(table.id, table.projectId),
    foreignKey({
      columns: [table.projectId],
      foreignColumns: [projects.id],
      name: "agent_sessions_project_id_fkey",
    }).onDelete("cascade"),
    foreignKey({
      columns: [table.sandboxId],
      foreignColumns: [agentSandboxes.id],
      name: "agent_sessions_sandbox_id_fkey",
    }).onDelete("set null"),
  ]
);

// One row per cloned repo in a sandbox, with that repo's PR branch progress.
export const agentSandboxRepos = pgTable(
  "agent_sandbox_repos",
  {
    sandboxId: uuid("sandbox_id").notNull(),
    repoId: bigint("repo_id", { mode: "number" }).notNull(),
    repoFullName: text("repo_full_name").notNull(),
    repoDir: text("repo_dir").notNull(),
    baseSha: text("base_sha").notNull(),
    baseBranch: text("base_branch"),
    branchName: text("branch_name"),
    branchLastPushedLocalSha: text("branch_last_pushed_local_sha"),
    branchRemoteHeadSha: text("branch_remote_head_sha"),
    updatedAt: timestamp("updated_at", { withTimezone: true, mode: "string" }).defaultNow().notNull(),
  },
  (table) => [
    primaryKey({ columns: [table.sandboxId, table.repoId], name: "agent_sandbox_repos_pkey" }),
    foreignKey({
      columns: [table.sandboxId],
      foreignColumns: [agentSandboxes.id],
      name: "agent_sandbox_repos_sandbox_id_fkey",
    }).onDelete("cascade"),
  ]
);

export const agentRecords = pgTable(
  "agent_records",
  {
    sessionId: uuid("session_id").notNull(),
    projectId: uuid("project_id").notNull(),
    id: bigint({ mode: "number" }).notNull(),
    type: text().notNull(),
    conversationId: bigint("conversation_id", { mode: "number" }),
    ownerConversationId: bigint("owner_conversation_id", { mode: "number" }),
    ownerTaskId: bigint("owner_task_id", { mode: "number" }),
    head: bigint({ mode: "number" }),
    commitSeq: bigint("commit_seq", { mode: "number" }),
    kind: text(),
    status: text(),
    abortRequested: boolean("abort_requested"),
    background: boolean(),
    requestId: text("request_id"),
    hasKey: boolean("has_key"),
    keyValue: text("key_value"),
    scopeKind: text("scope_kind"),
    scopeId: bigint("scope_id", { mode: "number" }),
    createdSeq: bigint("created_seq", { mode: "number" }),
    retiredSeq: bigint("retired_seq", { mode: "number" }),
    record: json().notNull(),
  },
  (table) => [
    primaryKey({ columns: [table.sessionId, table.id], name: "agent_records_pkey" }),
    index("agent_records_entries_idx")
      .on(table.sessionId, table.conversationId, table.id)
      .where(sql`type = 'entry'`),
    index("agent_records_tasks_idx").on(table.sessionId, table.status, table.id).where(sql`type = 'task'`),
    index("agent_records_live_tasks_idx")
      .on(table.sessionId)
      .where(sql`type = 'task' AND status <> 'terminal'`),
    index("agent_records_submissions_idx")
      .on(table.sessionId, table.conversationId, table.requestId)
      .where(sql`type = 'submission'`),
    index("agent_records_documents_idx")
      .on(table.sessionId, table.scopeKind, table.scopeId, table.kind, table.id)
      .where(sql`type = 'document'`),
    foreignKey({
      columns: [table.sessionId, table.projectId],
      foreignColumns: [agentSessions.id, agentSessions.projectId],
      name: "agent_records_session_id_project_id_fkey",
    }).onDelete("cascade"),
  ]
);

export const agentDocumentRevisions = pgTable(
  "agent_document_revisions",
  {
    sessionId: uuid("session_id").notNull(),
    projectId: uuid("project_id").notNull(),
    documentId: bigint("document_id", { mode: "number" }).notNull(),
    seq: bigint({ mode: "number" }).notNull(),
    kind: text().notNull(),
    version: integer().notNull(),
    content: json().notNull(),
  },
  (table) => [
    primaryKey({ columns: [table.sessionId, table.documentId, table.seq], name: "agent_document_revisions_pkey" }),
    foreignKey({
      columns: [table.sessionId, table.projectId],
      foreignColumns: [agentSessions.id, agentSessions.projectId],
      name: "agent_document_revisions_session_id_project_id_fkey",
    }).onDelete("cascade"),
  ]
);
