//! Storing uploaded trajectories, whatever surface they came through. A
//! trajectory is stored once per project and never changed: sending it again
//! reports the trace it already is.

use chrono::Utc;
use serde::Serialize;
use serde_json::Value;
use uuid::Uuid;

use super::{
    SOURCE_KIND,
    convert::{ConvertOptions, ConvertedTrajectory, convert_trajectory},
    document,
};
use crate::{
    ch::traces_agg::trace_exists,
    env::trace_imports::{MAX_EXPANDED_TRAJECTORY_BYTES, MAX_SPANS_PER_TRACE},
    trace_imports::{
        db::{self as imports_db, ItemStatus, UploadClaim},
        sink::{IngestContext, write_spans},
        worker::retried,
    },
};

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrajectoryResult {
    /// Position of the uploaded document this is about. One document gives one
    /// result today; an ATIF v2 file can hold several trajectories.
    pub index: usize,
    /// The document's own `trajectory_id`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trajectory_id: Option<String>,
    #[serde(flatten)]
    pub outcome: Outcome,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(
    tag = "status",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum Outcome {
    /// Handed to ingestion; readable once it is processed.
    Imported {
        trace_id: Uuid,
        span_count: usize,
    },
    /// Nothing was written.
    AlreadyPresent {
        trace_id: Uuid,
    },
    /// Nothing was written: another upload is storing it right now, and may
    /// still fail.
    InProgress {
        trace_id: Uuid,
    },
    /// The document can't be converted, so sending it again won't help.
    Invalid {
        error: String,
    },
    Failed {
        error: String,
    },
}

/// Stores each document as a trace. Results name their document by index; one
/// that can't be stored doesn't stop the others.
pub async fn upload_trajectories(
    ingest: &IngestContext,
    clickhouse: &clickhouse::Client,
    project_id: Uuid,
    documents: Vec<Value>,
) -> anyhow::Result<Vec<TrajectoryResult>> {
    let upload_id = Uuid::new_v4();
    let pool = &ingest.db.pool;
    imports_db::insert_upload(
        pool,
        upload_id,
        project_id,
        SOURCE_KIND,
        documents.len() as i32,
    )
    .await?;

    let mut results = Vec::with_capacity(documents.len());
    for (index, document) in documents.into_iter().enumerate() {
        let trajectory_id = document
            .get("trajectory_id")
            .and_then(Value::as_str)
            .map(str::to_string);
        let outcome = store(ingest, clickhouse, project_id, upload_id, document)
            .await
            .unwrap_or_else(|e| {
                log::error!("Trajectory upload {upload_id}: storing one failed: {e:?}");
                Outcome::Failed {
                    error: "Storing the trajectory failed. Try again.".to_string(),
                }
            });
        results.push(TrajectoryResult {
            index,
            trajectory_id,
            outcome,
        });
    }

    let skipped = results
        .iter()
        .filter(|result| {
            matches!(
                result.outcome,
                Outcome::AlreadyPresent { .. } | Outcome::InProgress { .. }
            )
        })
        .count();
    // The traces are stored; the sweep completes an upload left open.
    if let Err(e) = imports_db::finish_upload(pool, upload_id, skipped as i32).await {
        log::warn!("Trajectory upload {upload_id}: recording its end failed: {e:?}");
    }
    Ok(results)
}

async fn store(
    ingest: &IngestContext,
    clickhouse: &clickhouse::Client,
    project_id: Uuid,
    upload_id: Uuid,
    document: Value,
) -> anyhow::Result<Outcome> {
    if let Err(error) = document::validate(&document) {
        return Ok(Outcome::Invalid { error });
    }
    // Written by an SDK that also sent its spans here: they are the trace.
    for trace_id in document::exported_trace_ids(&document) {
        if trace_exists(clickhouse, project_id, trace_id).await? {
            return Ok(Outcome::AlreadyPresent { trace_id });
        }
    }

    let identity = document::identity(&document);
    let trace_id = document::trace_id(project_id, &identity);
    let converted = convert_trajectory(
        &document,
        &ConvertOptions {
            project_id,
            trace_id,
            received_at: Utc::now(),
        },
    );
    drop(document);
    if let Err(error) = check_size(&converted) {
        return Ok(Outcome::Invalid { error });
    }

    let pool = &ingest.db.pool;
    let start_time = converted.start_time();
    let claim = imports_db::claim_uploaded_item(
        pool, upload_id, project_id, &identity, trace_id, start_time,
    )
    .await?;
    match claim {
        UploadClaim::Claimed => {}
        UploadClaim::Held(ItemStatus::Copied) => {
            return Ok(Outcome::AlreadyPresent { trace_id });
        }
        UploadClaim::Held(ItemStatus::Pending | ItemStatus::Copying) => {
            return Ok(Outcome::InProgress { trace_id });
        }
        UploadClaim::Held(ItemStatus::Failed) => {
            return Ok(Outcome::Failed {
                error: format!(
                    "An earlier upload did not finish, so trace {trace_id} may be incomplete"
                ),
            });
        }
    }

    match write_spans(ingest, project_id, upload_id, converted.spans()).await {
        Ok(span_count) => {
            // The spans are out, so a failure here must not read as one. But the
            // sweep fails an item left `copying`, and later uploads with it.
            let marked = retried(|| {
                imports_db::mark_item_copied(
                    pool,
                    upload_id,
                    &identity,
                    span_count as i32,
                    start_time,
                )
            })
            .await;
            if let Err(e) = marked {
                log::warn!("Trajectory upload {upload_id}: marking {trace_id} failed: {e:?}");
            }
            Ok(Outcome::Imported {
                trace_id,
                span_count,
            })
        }
        Err(e) => {
            let error = e.to_string();
            if e.partly_stored {
                imports_db::fail_item(pool, upload_id, &identity, ItemStatus::Copying, &error)
                    .await?;
            } else {
                retried(|| imports_db::release_item(pool, upload_id, &identity, &error)).await?;
            }
            Err(e.into())
        }
    }
}

fn check_size(converted: &ConvertedTrajectory) -> Result<(), String> {
    let max_spans = MAX_SPANS_PER_TRACE.get();
    if converted.span_count() > max_spans {
        return Err(format!(
            "the trajectory converts to {} spans; at most {max_spans} are supported",
            converted.span_count()
        ));
    }
    let (expanded, max_expanded) = (
        converted.expanded_bytes(),
        MAX_EXPANDED_TRAJECTORY_BYTES.get(),
    );
    if expanded > max_expanded {
        let mb = |bytes: u64| bytes.div_ceil(1024 * 1024);
        return Err(format!(
            "the trajectory is too long: its model calls add up to {} MB of input; at most {} MB is supported",
            mb(expanded),
            mb(max_expanded)
        ));
    }
    Ok(())
}
