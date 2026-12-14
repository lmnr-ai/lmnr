import { clickhouseClient } from "@/lib/clickhouse/client";
import { acquireBackfillLock } from "@/lib/clickhouse/scripts/backfill-lock";

// Stamps `signal_event_summaries.event_timestamp` (migration 96) on rows written
// before the clusterer filled it, from each event's `signal_events.timestamp`.
// Fire-and-forget on frontend boot. The data is the progress record: a project
// is done once none of its unstamped rows has a live event (rows of discarded
// events stay at epoch, and are rechecked with one cheap query per boot).
//
// Per project: the project's event timestamps go into a Join-engine table and
// one `ALTER TABLE ... UPDATE` reads them through `joinGet`. The mutation reads
// that table while it runs, so it is only emptied once the mutation is done.
// Mutations are async here and polled, because a large one outlasts the
// client's request timeout.

const LOG = "[summary-event-timestamps-backfill]";
const LOCK_KEY = "summary_event_timestamps_backfill_lock";
const JOIN_TABLE = "summary_event_timestamps_backfill";
const UNSTAMPED = "event_timestamp = toDateTime64(0, 9, 'UTC')";
const POLL_MS = 2_000;

const ch = () => clickhouseClient;

const rows = async <T>(query: string, query_params?: Record<string, unknown>): Promise<T[]> => {
  const rs = await ch().query({ query, query_params, format: "JSONEachRow" });
  return rs.json<T>();
};

const command = (query: string, query_params?: Record<string, unknown>) =>
  ch().command({ query, query_params, clickhouse_settings: { async_insert: 0 } });

const currentDatabase = async (): Promise<string> =>
  (await rows<{ db: string }>(`SELECT currentDatabase() AS db`))[0].db;

const projectsWithUnstampedRows = async (): Promise<string[]> =>
  (await rows<{ id: string }>(`SELECT DISTINCT project_id AS id FROM signal_event_summaries WHERE ${UNSTAMPED}`)).map(
    (r) => r.id
  );

// FINAL, the same rows `stampProject` loads: without it a discarded event's tombstone (and its older live
// version) still matches, joinGet finds nothing, and the project is re-stamped on every boot.
const needsStamping = async (projectId: string): Promise<boolean> =>
  (
    await rows(
      `SELECT 1 FROM signal_event_summaries
       WHERE project_id = {projectId:UUID} AND ${UNSTAMPED}
         AND (signal_id, event_id) IN (
           SELECT signal_id, id FROM signal_events FINAL WHERE project_id = {projectId:UUID}
         )
       LIMIT 1`,
      { projectId }
    )
  ).length > 0;

// Throws on a failed mutation (killing it), so the Join table is never emptied under a live one.
const waitForMutations = async (lostLease: () => boolean): Promise<void> => {
  for (;;) {
    const pending = await rows<{ id: string; failure: string }>(
      `SELECT mutation_id AS id, latest_fail_reason AS failure FROM system.mutations
       WHERE database = currentDatabase() AND table = 'signal_event_summaries' AND NOT is_done
         AND position(command, {joinTable:String}) > 0`,
      { joinTable: JOIN_TABLE }
    );
    if (pending.length === 0) return;
    const failed = pending.find((m) => m.failure);
    if (failed) {
      await command(
        `KILL MUTATION WHERE database = currentDatabase() AND table = 'signal_event_summaries' AND mutation_id = {id:String}`,
        { id: failed.id }
      );
      throw new Error(`mutation ${failed.id} failed: ${failed.failure}`);
    }
    // Losing the lease does not stop a running mutation: keep the Join table until it ends.
    if (lostLease()) console.warn(`${LOG} lease lost while a mutation is running; waiting for it anyway`);
    await new Promise((resolve) => setTimeout(resolve, POLL_MS));
  }
};

const stampProject = async (db: string, projectId: string, lostLease: () => boolean): Promise<void> => {
  await command(`TRUNCATE TABLE ${JOIN_TABLE}`);
  await command(
    `INSERT INTO ${JOIN_TABLE}
     SELECT project_id, signal_id, id, timestamp FROM signal_events FINAL WHERE project_id = {projectId:UUID}`,
    { projectId }
  );
  await ch().command({
    query: `ALTER TABLE signal_event_summaries
      UPDATE event_timestamp = joinGet('${db}.${JOIN_TABLE}', 'timestamp', project_id, signal_id, event_id)
      WHERE project_id = {projectId:UUID} AND ${UNSTAMPED}`,
    query_params: { projectId },
    clickhouse_settings: { mutations_sync: "0", allow_nondeterministic_mutations: 1 },
  });
  await waitForMutations(lostLease);
};

const runBackfill = async (lostLease: () => boolean): Promise<void> => {
  const db = await currentDatabase();
  await command(
    `CREATE TABLE IF NOT EXISTS ${JOIN_TABLE}
     (project_id UUID, signal_id UUID, id UUID, timestamp DateTime64(9, 'UTC'))
     ENGINE = Join(ANY, LEFT, project_id, signal_id, id)`
  );
  // A run that died mid-mutation left it reading the Join table; let it finish first.
  await waitForMutations(lostLease);

  let stamped = 0;
  for (const projectId of await projectsWithUnstampedRows()) {
    if (lostLease()) return;
    if (!(await needsStamping(projectId))) continue;
    await stampProject(db, projectId, lostLease);
    stamped++;
  }
  await command(`DROP TABLE IF EXISTS ${JOIN_TABLE}`);
  if (stamped > 0) console.log(`${LOG} stamped event timestamps for ${stamped} projects`);
};

export const startSummaryEventTimestampsBackfill = async (): Promise<void> => {
  const lock = await acquireBackfillLock(LOCK_KEY);
  if (!lock) {
    console.log(`${LOG} another replica holds the lock; skipping`);
    return;
  }
  try {
    await runBackfill(lock.lost);
  } catch (error) {
    console.error(`${LOG} FAILED; next boot retries the remaining projects`, error);
  } finally {
    await lock.release();
  }
};
