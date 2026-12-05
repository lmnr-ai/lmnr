import assert from "node:assert/strict";
import { afterEach, beforeEach, mock, test } from "node:test";

import type { ClickHouseClient } from "@clickhouse/client";

import { ensureClickhouseTenantPolicies } from "@/lib/clickhouse/tenant-policies";

const envKeys = ["CLICKHOUSE_USER", "CLICKHOUSE_RO_USER", "CLICKHOUSE_TENANT_ROW_POLICIES"] as const;
const originalEnv = Object.fromEntries(envKeys.map((key) => [key, process.env[key]]));

const FILTER = "project_id = toUUIDOrZero(substring(initialQueryID(), 1, 36))";

beforeEach(() => {
  process.env.CLICKHOUSE_USER = "ch_admin";
  process.env.CLICKHOUSE_RO_USER = "ch_ro";
  process.env.CLICKHOUSE_TENANT_ROW_POLICIES = "true";
  mock.method(console, "warn", () => {});
  mock.method(console, "error", () => {});
});

afterEach(() => {
  mock.restoreAll();
  for (const key of envKeys) {
    if (originalEnv[key] === undefined) {
      delete process.env[key];
    } else {
      process.env[key] = originalEnv[key];
    }
  }
});

const OBJECTS = [
  { name: "spans", is_view: 0, has_project_id: 1 },
  { name: "traces_v1", is_view: 1, has_project_id: 0 },
  { name: "_migrations", is_view: 0, has_project_id: 0 },
];

type Policy = { short_name: string; database: string; table: string; select_filter: string; apply_to_list: string[] };

function clickhouseMock({
  policies = [] as Policy[],
  adminSeesRows = true,
  failOn = undefined as string | undefined,
  failQueryOn = undefined as string | undefined,
} = {}) {
  const command = mock.fn(async ({ query }: { query: string }) => {
    if (failOn && query.includes(failOn)) {
      throw new Error("ACCESS_DENIED");
    }
    return {};
  });
  const query = mock.fn(async ({ query }: { query: string }) => {
    if (failQueryOn && query.includes(failQueryOn)) {
      throw new Error("TIMEOUT");
    }
    const rows = query.includes("system.row_policies")
      ? policies
      : query.includes("system.tables")
        ? OBJECTS
        : [{ ok: adminSeesRows ? 1 : 0 }];
    return { json: async () => rows };
  });
  const statements = () => command.mock.calls.map((call) => call.arguments[0].query);
  return { client: { command, query } as unknown as ClickHouseClient, statements };
}

test("creates the cache constraint, a tenant policy per project table, an allow per view, then the deny", async () => {
  const { client, statements } = clickhouseMock();

  await ensureClickhouseTenantPolicies(client);

  assert.deepEqual(statements(), [
    "CREATE SETTINGS PROFILE OR REPLACE lmnr_tenant_reader SETTINGS use_query_cache = 0 CONST TO ch_ro",
    `CREATE ROW POLICY OR REPLACE lmnr_tenant ON default.spans USING ${FILTER} TO ch_ro`,
    "CREATE ROW POLICY OR REPLACE lmnr_tenant_view ON default.traces_v1 USING 1 TO ch_ro",
    "CREATE ROW POLICY OR REPLACE lmnr_tenant_deny ON default.* USING 0 TO ch_ro",
  ]);
});

test("leaves policies that already match alone", async () => {
  const { client, statements } = clickhouseMock({
    policies: [
      {
        short_name: "lmnr_tenant",
        database: "default",
        table: "spans",
        select_filter: FILTER,
        apply_to_list: ["ch_ro"],
      },
      {
        short_name: "lmnr_tenant_view",
        database: "default",
        table: "traces_v1",
        select_filter: "1",
        apply_to_list: ["other"],
      },
      { short_name: "lmnr_tenant_deny", database: "default", table: "", select_filter: "0", apply_to_list: ["ch_ro"] },
    ],
  });

  await ensureClickhouseTenantPolicies(client);

  assert.deepEqual(statements(), [
    "CREATE SETTINGS PROFILE OR REPLACE lmnr_tenant_reader SETTINGS use_query_cache = 0 CONST TO ch_ro",
    "CREATE ROW POLICY OR REPLACE lmnr_tenant_view ON default.traces_v1 USING 1 TO ch_ro",
  ]);
});

test("installs the deny even when an object could not get its own policy, and names the object", async () => {
  const { client, statements } = clickhouseMock({ failOn: "ON default.traces_v1" });

  await ensureClickhouseTenantPolicies(client);

  assert.ok(statements().includes("CREATE ROW POLICY OR REPLACE lmnr_tenant_deny ON default.* USING 0 TO ch_ro"));
  const errors = (console.error as unknown as ReturnType<typeof mock.fn>).mock.calls;
  assert.equal(errors.length, 1);
  assert.match(String(errors[0].arguments[0]), /traces_v1 \(ACCESS_DENIED\)/);
});

test("keeps a deny from an earlier boot when an object fails", async () => {
  const deny = {
    short_name: "lmnr_tenant_deny",
    database: "default",
    table: "",
    select_filter: "0",
    apply_to_list: ["ch_ro"],
  };
  const { client, statements } = clickhouseMock({ policies: [deny], failOn: "ON default.traces_v1" });

  await ensureClickhouseTenantPolicies(client);

  assert.ok(statements().every((query) => !query.startsWith("DROP")));
});

test("drops everything again, deny first, when the admin user loses its rows", async () => {
  const deny = {
    short_name: "lmnr_tenant_deny",
    database: "default",
    table: "",
    select_filter: "0",
    apply_to_list: ["ch_ro"],
  };
  const spans = {
    short_name: "lmnr_tenant",
    database: "default",
    table: "spans",
    select_filter: FILTER,
    apply_to_list: ["ch_ro"],
  };
  const { client, statements } = clickhouseMock({ policies: [spans, deny], adminSeesRows: false });

  await ensureClickhouseTenantPolicies(client);

  assert.deepEqual(statements().slice(-3), [
    "DROP ROW POLICY IF EXISTS lmnr_tenant_deny ON `default`.*",
    "DROP ROW POLICY IF EXISTS lmnr_tenant ON `default`.`spans`",
    "DROP SETTINGS PROFILE IF EXISTS lmnr_tenant_reader",
  ]);
});

test("creates no policy when the cache constraint fails", async () => {
  const { client, statements } = clickhouseMock({ failOn: "CREATE SETTINGS PROFILE" });

  await ensureClickhouseTenantPolicies(client);

  assert.ok(statements().every((query) => !query.includes("ROW POLICY")));
});

test("keeps the cache constraint when the admin check fails", async () => {
  const { client, statements } = clickhouseMock({ failQueryOn: "_migrations" });

  await ensureClickhouseTenantPolicies(client);

  assert.equal(
    statements()[0],
    "CREATE SETTINGS PROFILE OR REPLACE lmnr_tenant_reader SETTINGS use_query_cache = 0 CONST TO ch_ro"
  );
  assert.ok(statements().includes("CREATE ROW POLICY OR REPLACE lmnr_tenant_deny ON default.* USING 0 TO ch_ro"));
  assert.ok(statements().every((query) => !query.startsWith("DROP")));
});

test("leaves existing policies alone unless the flag says true or false", async () => {
  for (const mode of [undefined, "", "1"]) {
    if (mode === undefined) {
      delete process.env.CLICKHOUSE_TENANT_ROW_POLICIES;
    } else {
      process.env.CLICKHOUSE_TENANT_ROW_POLICIES = mode;
    }
    const { client, statements } = clickhouseMock();

    await ensureClickhouseTenantPolicies(client);

    assert.deepEqual(statements(), []);
  }
});

test("drops the policies, deny first, when set to false", async () => {
  process.env.CLICKHOUSE_TENANT_ROW_POLICIES = "false";
  const { client, statements } = clickhouseMock({
    policies: [
      {
        short_name: "lmnr_tenant",
        database: "default",
        table: "spans",
        select_filter: FILTER,
        apply_to_list: ["ch_ro"],
      },
      { short_name: "lmnr_tenant_deny", database: "default", table: "", select_filter: "0", apply_to_list: ["ch_ro"] },
    ],
  });

  await ensureClickhouseTenantPolicies(client);

  assert.deepEqual(statements(), [
    "DROP ROW POLICY IF EXISTS lmnr_tenant_deny ON `default`.*",
    "DROP ROW POLICY IF EXISTS lmnr_tenant ON `default`.`spans`",
    "DROP SETTINGS PROFILE IF EXISTS lmnr_tenant_reader",
  ]);
});

const setRoUser = (roUser: string | undefined) => {
  if (roUser === undefined) {
    delete process.env.CLICKHOUSE_RO_USER;
  } else {
    process.env.CLICKHOUSE_RO_USER = roUser;
  }
};

test("creates nothing without a dedicated read-only user", async () => {
  for (const roUser of [undefined, "ch_admin", "not an identifier"]) {
    setRoUser(roUser);
    const { client, statements } = clickhouseMock();

    await ensureClickhouseTenantPolicies(client);

    assert.deepEqual(statements(), []);
  }
});

test("drops the policies when set to false, whatever the read-only user is", async () => {
  process.env.CLICKHOUSE_TENANT_ROW_POLICIES = "false";
  const deny = {
    short_name: "lmnr_tenant_deny",
    database: "default",
    table: "",
    select_filter: "0",
    apply_to_list: ["old_ro"],
  };
  for (const roUser of [undefined, "ch_admin", "not an identifier"]) {
    setRoUser(roUser);
    const { client, statements } = clickhouseMock({ policies: [deny] });

    await ensureClickhouseTenantPolicies(client);

    assert.deepEqual(statements(), [
      "DROP ROW POLICY IF EXISTS lmnr_tenant_deny ON `default`.*",
      "DROP SETTINGS PROFILE IF EXISTS lmnr_tenant_reader",
    ]);
  }
});
