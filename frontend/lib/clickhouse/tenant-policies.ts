import type { ClickHouseClient } from "@clickhouse/client";

import { getDedicatedReadonlyUser } from "@/lib/clickhouse/postgres-engine";

/**
 * Row-level tenant isolation on the query API's ClickHouse user, a layer under
 * the query-engine validator: even SQL that slips past it reads only the project
 * the app-server bound the query to. The app-server sends every read-only query
 * with `query_id = {project_id}-{uuid}` (`ClickhouseReadonlyClient::query`); no SQL
 * can change a query id, and parallel replicas inherit it as `initialQueryID()`.
 * Any other query id (ClickHouse generates a random UUID when none is sent)
 * parses to no project or a random one, so reads fail closed.
 * See `docs/internal/sql-query-engine.md`.
 *
 * Opt-in (`CLICKHOUSE_TENANT_ROW_POLICIES=true`): app-server must send the query
 * id before these exist, or every read-only query returns no rows. `false` drops
 * them again; unset leaves whatever exists, so policies applied by hand survive deploys.
 */

const TENANT_FILTER = "project_id = toUUIDOrZero(substring(initialQueryID(), 1, 36))";
const TENANT_POLICY = "lmnr_tenant";
/** Views are `SQL SECURITY INVOKER`, so the tenant policies on their tables already apply. */
const VIEW_POLICY = "lmnr_tenant_view";
/** Table-level policies override it, so a table without one returns no rows. */
const DENY_POLICY = "lmnr_tenant_deny";
/** The query cache keys on SQL text and settings, not the query id: it would serve one tenant's rows to another. */
const SETTINGS_PROFILE = "lmnr_tenant_reader";

const identRe = /^[A-Za-z_][A-Za-z0-9_]*$/;

type ChObject = { name: string; is_view: number; has_project_id: number };
type ChPolicy = { short_name: string; database: string; table: string; select_filter: string; apply_to_list: string[] };

const errorMessage = (error: unknown) => (error instanceof Error ? error.message : String(error));

const queryRows = async <T>(client: ClickHouseClient, query: string): Promise<T[]> => {
  const rs = await client.query({ query, format: "JSONEachRow" });
  return rs.json<T>();
};

const listObjects = (client: ClickHouseClient) =>
  queryRows<ChObject>(
    client,
    `SELECT t.name AS name, t.engine = 'View' AS is_view, c.table != '' AS has_project_id
     FROM system.tables AS t
     LEFT JOIN (
       SELECT table FROM system.columns WHERE database = 'default' AND name = 'project_id' AND type = 'UUID'
     ) AS c ON c.table = t.name
     WHERE t.database = 'default' AND NOT t.is_temporary AND t.engine != 'Dictionary'`
  );

const listPolicies = (client: ClickHouseClient) =>
  queryRows<ChPolicy>(
    client,
    `SELECT short_name, database, table, select_filter, apply_to_list FROM system.row_policies
     WHERE short_name IN ('${TENANT_POLICY}', '${VIEW_POLICY}', '${DENY_POLICY}')`
  );

const dropTenantPolicies = async (client: ClickHouseClient): Promise<void> => {
  const policies = await listPolicies(client);
  // The deny goes first, so no table or view is ever left with it alone.
  policies.sort((a, b) => Number(b.short_name === DENY_POLICY) - Number(a.short_name === DENY_POLICY));
  for (const { short_name, database, table } of policies) {
    await client.command({
      query: `DROP ROW POLICY IF EXISTS ${short_name} ON \`${database}\`.${table ? `\`${table}\`` : "*"}`,
    });
  }
  await client.command({ query: `DROP SETTINGS PROFILE IF EXISTS ${SETTINGS_PROFILE}` });
};

const createTenantPolicies = async (client: ClickHouseClient, user: string): Promise<void> => {
  // Before any policy: the policies must never be active without the cache lock.
  await client.command({
    query: `CREATE SETTINGS PROFILE OR REPLACE ${SETTINGS_PROFILE} SETTINGS use_query_cache = 0 CONST TO ${user}`,
  });

  const existing = new Map(
    (await listPolicies(client)).map((p) => [`${p.short_name} ${p.table}`, `${p.select_filter} ${p.apply_to_list}`])
  );
  // Only missing or changed policies are written: every boot replacing them all
  // would churn access storage under live queries.
  const ensurePolicy = async (name: string, table: string, filter: string) => {
    if (existing.get(`${name} ${table}`) !== `${filter} ${user}`) {
      const on = table ? `default.${table}` : "default.*";
      await client.command({ query: `CREATE ROW POLICY OR REPLACE ${name} ON ${on} USING ${filter} TO ${user}` });
    }
  };

  const uncovered: string[] = [];
  for (const { name, is_view, has_project_id } of await listObjects(client)) {
    // Neither a view nor a tenant table: only the deny covers it (e.g. `_migrations`).
    if (!is_view && !has_project_id) {
      continue;
    }
    try {
      if (!identRe.test(name)) {
        throw new Error("not a simple identifier");
      }
      await ensurePolicy(is_view ? VIEW_POLICY : TENANT_POLICY, name, is_view ? "1" : TENANT_FILTER);
    } catch (error) {
      uncovered.push(`${name} (${errorMessage(error)})`);
    }
  }

  // Even when some objects failed: without the deny, a tenant table left with no
  // policy would be readable across tenants. They read empty until a boot covers them.
  await ensurePolicy(DENY_POLICY, "", "0");

  // A server with `users_without_row_policies_can_read_rows = false` would hide
  // every row from the users that have no policy, ingestion and this one included.
  const [{ ok }] = await queryRows<{ ok: number }>(client, "SELECT count() > 0 AS ok FROM _migrations");
  if (!ok) {
    await dropTenantPolicies(client);
    console.error("ClickHouse tenant row policies hid rows from the admin user; dropped them again.");
    return;
  }

  if (uncovered.length > 0) {
    console.error(
      `ClickHouse tenant row policies: ${uncovered.length} object(s) have no policy and return no rows to the SQL API: ${uncovered.join("; ")}`
    );
  }
};

export const ensureClickhouseTenantPolicies = async (client: ClickHouseClient): Promise<void> => {
  const mode = process.env.CLICKHOUSE_TENANT_ROW_POLICIES?.trim();
  try {
    if (mode === "false") {
      // Found by name, so removal works whatever CLICKHOUSE_RO_USER is now.
      await dropTenantPolicies(client);
    } else if (mode === "true") {
      const user = getDedicatedReadonlyUser("tenant row policies");
      if (user) {
        await createTenantPolicies(client, user);
      }
    }
  } catch (error) {
    console.error(
      `ClickHouse tenant row policies: ${mode === "true" ? "setup" : "removal"} failed:`,
      errorMessage(error)
    );
  }
};
