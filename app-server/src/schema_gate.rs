//! Holds back schema-dependent work until the frontend, which owns and applies
//! the Postgres and ClickHouse migrations on boot, has applied the ones this
//! build was released with. The expectations come from `env::schema_gate`; with
//! neither set (OSS images, Cloud, local dev) the gate starts open.
//!
//! The migrators' own trackers are the source of truth, so a newer frontend
//! (schema ahead of this build) passes as well.

use std::{future::Future, sync::Arc, time::Duration};

use sqlx::AssertSqlSafe;
use tokio::sync::watch;

use crate::{db::DB, env};

const POLL_INTERVAL: Duration = Duration::from_secs(5);
/// One "still waiting" log line per this many polls (~1 min).
const LOG_EVERY_POLLS: u32 = 12;

#[derive(Clone)]
pub struct SchemaGate {
    open: watch::Receiver<bool>,
}

impl SchemaGate {
    pub fn start(db: Arc<DB>, clickhouse: clickhouse::Client) -> Self {
        let postgres = env::schema_gate::POSTGRES_MIGRATION.get();
        let clickhouse_version = env::schema_gate::CLICKHOUSE_MIGRATION.get();
        if postgres == 0 && clickhouse_version == 0 {
            return Self::open();
        }

        log::info!(
            "Schema gate: waiting for Postgres migration >= {postgres}, ClickHouse migration >= {clickhouse_version} (0 = not checked)"
        );
        let (tx, rx) = watch::channel(false);
        tokio::spawn(async move {
            let mut polls: u32 = 0;
            loop {
                match pending(&db, &clickhouse, postgres, clickhouse_version).await {
                    None => break,
                    Some(reason) => {
                        if polls % LOG_EVERY_POLLS == 0 {
                            log::warn!(
                                "Schema gate: {reason}. Waiting for the frontend to apply migrations; workers and readiness are held back."
                            );
                        }
                    }
                }
                polls += 1;
                tokio::time::sleep(POLL_INTERVAL).await;
            }
            log::info!("Schema gate: migrations applied, opening");
            let _ = tx.send(true);
        });
        Self { open: rx }
    }

    pub fn open() -> Self {
        let (_, rx) = watch::channel(true);
        Self { open: rx }
    }

    pub fn is_open(&self) -> bool {
        *self.open.borrow()
    }

    pub async fn wait(&self) {
        // Errs only if the poller died before opening; let work through rather
        // than hold it forever.
        let _ = self.open.clone().wait_for(|open| *open).await;
    }

    /// `fut`, started once the gate is open.
    pub fn gated<F: Future>(&self, fut: F) -> impl Future<Output = F::Output> + use<F> {
        let gate = self.clone();
        async move {
            gate.wait().await;
            fut.await
        }
    }
}

/// `None` once both trackers reach their expectation, else why not. A missing
/// tracker table (fresh install, migrator not run yet) counts as not reached.
async fn pending(
    db: &DB,
    clickhouse: &clickhouse::Client,
    postgres: i64,
    clickhouse_version: u32,
) -> Option<String> {
    if postgres > 0 {
        // The schema comes from our own env, quoted as an identifier.
        let query = format!(
            "SELECT max(created_at) FROM {}.__drizzle_migrations",
            quote_ident(&drizzle_tracker_schema(&env::database::SCHEMA.get()))
        );
        match sqlx::query_scalar::<_, Option<i64>>(AssertSqlSafe(query))
            .fetch_one(&db.pool)
            .await
        {
            Ok(Some(applied)) if applied >= postgres => {}
            Ok(applied) => {
                return Some(format!(
                    "Postgres migration {} < {postgres}",
                    applied.unwrap_or(0)
                ));
            }
            Err(e) => return Some(format!("Postgres migrations not readable ({e})")),
        }
    }

    if clickhouse_version > 0 {
        match clickhouse
            .query("SELECT max(version) FROM _migrations")
            .fetch_one::<u32>()
            .await
        {
            Ok(applied) if applied >= clickhouse_version => {}
            Ok(applied) => {
                return Some(format!(
                    "ClickHouse migration {applied} < {clickhouse_version}"
                ));
            }
            Err(e) => return Some(format!("ClickHouse migrations not readable ({e})")),
        }
    }

    None
}

/// Where the frontend's drizzle migrator keeps its tracker: drizzle's own
/// `drizzle` schema for `public`, else inside `POSTGRES_SCHEMA` (see
/// `instrumentation.ts`).
fn drizzle_tracker_schema(postgres_schema: &str) -> String {
    if postgres_schema.eq_ignore_ascii_case("public") {
        "drizzle".to_string()
    } else {
        postgres_schema.to_string()
    }
}

fn quote_ident(ident: &str) -> String {
    format!("\"{}\"", ident.replace('"', "\"\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracker_schema_follows_the_frontend_migrator() {
        assert_eq!(drizzle_tracker_schema("public"), "drizzle");
        assert_eq!(drizzle_tracker_schema("PUBLIC"), "drizzle");
        assert_eq!(drizzle_tracker_schema("laminar"), "laminar");
        assert_eq!(drizzle_tracker_schema("Laminar"), "Laminar");
    }

    #[test]
    fn quote_ident_escapes_quotes() {
        assert_eq!(quote_ident("drizzle"), "\"drizzle\"");
        assert_eq!(quote_ident("a\"b"), "\"a\"\"b\"");
    }

    #[tokio::test]
    async fn open_gate_lets_work_through() {
        let gate = SchemaGate::open();
        assert!(gate.is_open());
        assert_eq!(gate.gated(async { 1 }).await, 1);
    }
}
