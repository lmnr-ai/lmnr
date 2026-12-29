//! Storing uploaded trajectories, whatever surface they came through. A
//! trajectory is stored once per project and never changed: sending it again
//! reports the trace it already is. One that marks its turns is a trace per turn,
//! each stored once, so sending it again after it grew adds its new turns.

use chrono::Utc;
use serde::Serialize;
use serde_json::Value;
use sqlx::PgPool;
use uuid::Uuid;

use super::{
    SOURCE_KIND,
    convert::{ConvertOptions, ConvertedTrace, ConvertedTrajectory, convert_trajectory},
    document::{self, Document},
    reader,
};
use crate::{
    ch::traces_agg::trace_exists,
    env::trace_imports::MAX_SPANS_PER_TRACE,
    trace_imports::{
        db::{self as imports_db, ItemStatus, UploadClaim},
        sink::{IngestContext, write_spans},
        worker::retried,
    },
};

/// Turns are claimed and written this many spans at a time. If this replica dies,
/// the claimed ones can't be stored again, since nothing says which spans are out,
/// so that is only one group. Not one turn: every queue message repeats the
/// history its spans refer to.
const GROUP_SPANS: usize = 500;

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrajectoryResult {
    /// Position of the uploaded document this is about. An ATIF v2 file gives a
    /// result per root trajectory, and one that marks its turns a result per turn.
    pub index: usize,
    /// The document's own `trajectory_id`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trajectory_id: Option<String>,
    /// The turn this is about, when the trajectory marks its turns.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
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

/// Stores each trajectory of the documents as a trace. Results name their
/// document by index; one that can't be stored doesn't stop the others.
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
        let trajectories = match document::read(document) {
            Ok(trajectories) => trajectories,
            Err(error) => {
                results.push(TrajectoryResult {
                    index,
                    trajectory_id: None,
                    turn_id: None,
                    outcome: Outcome::Invalid { error },
                });
                continue;
            }
        };
        for trajectory in trajectories {
            let trajectory_id =
                reader::text(&trajectory.trajectory, "trajectory_id").map(str::to_string);
            let outcomes = store(ingest, clickhouse, project_id, upload_id, trajectory)
                .await
                .unwrap_or_else(|e| {
                    log::error!("Trajectory upload {upload_id}: storing one failed: {e:?}");
                    vec![(None, storing_failed())]
                });
            results.extend(
                outcomes
                    .into_iter()
                    .map(|(turn_id, outcome)| TrajectoryResult {
                        index,
                        trajectory_id: trajectory_id.clone(),
                        turn_id,
                        outcome,
                    }),
            );
        }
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

/// Stores a trajectory as one trace, or as one per turn when it marks its turns.
/// An outcome for each, with the turn's id.
async fn store(
    ingest: &IngestContext,
    clickhouse: &clickhouse::Client,
    project_id: Uuid,
    upload_id: Uuid,
    document: Document,
) -> anyhow::Result<Vec<(Option<String>, Outcome)>> {
    let Document {
        trajectory,
        identity,
    } = document;
    if let Err(error) = document::validate(&trajectory) {
        return Ok(vec![(None, Outcome::Invalid { error })]);
    }
    // Written by an SDK that also sent its spans here: they are the trace.
    for trace_id in document::exported_trace_ids(&trajectory) {
        if trace_exists(clickhouse, project_id, trace_id).await? {
            return Ok(vec![(None, Outcome::AlreadyPresent { trace_id })]);
        }
    }

    let converted = convert_trajectory(
        &trajectory,
        &ConvertOptions {
            project_id,
            trace_id: document::trace_id(project_id, &identity),
            received_at: Utc::now(),
        },
    );
    drop(trajectory);

    let mut outcomes = Vec::with_capacity(converted.traces.len());
    let mut has_failed = false;
    for group in groups(&converted.traces) {
        if has_failed {
            // Not claimed, so another upload can store them.
            outcomes.extend(group.iter().map(|_| storing_failed()));
            continue;
        }
        let (stored, is_written) =
            store_group(ingest, project_id, upload_id, &identity, &converted, group).await;
        outcomes.extend(stored);
        has_failed = !is_written;
    }
    let turn_ids = converted.traces.iter().map(|trace| trace.turn_id.clone());
    Ok(turn_ids.zip(outcomes).collect())
}

/// A trajectory's traces in runs of about [`GROUP_SPANS`] spans.
fn groups(traces: &[ConvertedTrace]) -> impl Iterator<Item = &[ConvertedTrace]> {
    let mut rest = traces;
    std::iter::from_fn(move || {
        let mut spans = 0;
        let len = rest
            .iter()
            .take_while(|trace| {
                let fits = spans < GROUP_SPANS;
                spans += trace.span_count;
                fits
            })
            .count();
        let (group, after) = rest.split_at(len);
        rest = after;
        (!group.is_empty()).then_some(group)
    })
}

/// Claims and writes some of a trajectory's traces. Returns their outcomes, and
/// whether the queue took all it was given.
async fn store_group(
    ingest: &IngestContext,
    project_id: Uuid,
    upload_id: Uuid,
    identity: &str,
    converted: &ConvertedTrajectory,
    group: &[ConvertedTrace],
) -> (Vec<Outcome>, bool) {
    let pool = &ingest.db.pool;
    let mut outcomes = Vec::with_capacity(group.len());
    // Positions in `group` of the traces to write, with their identities.
    let mut claimed = Vec::new();
    for (position, trace) in group.iter().enumerate() {
        let identity = match &trace.turn_id {
            Some(turn_id) => document::turn_identity(identity, turn_id),
            None => identity.to_string(),
        };
        outcomes.push(
            match claim(pool, upload_id, project_id, &identity, trace).await {
                Ok(Some(outcome)) => outcome,
                Ok(None) => {
                    claimed.push((position, identity));
                    Outcome::Imported {
                        trace_id: trace.trace_id,
                        span_count: trace.span_count,
                    }
                }
                // Of this trace only: the ones claimed before it must not stay claimed.
                Err(e) => {
                    log::error!(
                        "Trajectory upload {upload_id}: claiming {} failed: {e:?}",
                        trace.trace_id
                    );
                    storing_failed()
                }
            },
        );
    }

    let to_write: Vec<&ConvertedTrace> = claimed
        .iter()
        .map(|(position, _)| &group[*position])
        .collect();
    let spans = converted.spans_of(&to_write);
    let Err(e) = write_spans(ingest, project_id, upload_id, spans).await else {
        for (position, identity) in claimed {
            mark_copied(pool, upload_id, &identity, &group[position]).await;
        }
        return (outcomes, true);
    };

    log::error!("Trajectory upload {upload_id}: writing spans failed: {e:?}");
    let mut written = e.written;
    let error = e.to_string();
    for (position, identity) in claimed {
        let trace = &group[position];
        if written >= trace.span_count {
            written -= trace.span_count;
            mark_copied(pool, upload_id, &identity, trace).await;
            continue;
        }
        let recorded = if written > 0 {
            imports_db::fail_item(pool, upload_id, &identity, ItemStatus::Copying, &error).await
        } else {
            retried(|| imports_db::release_item(pool, upload_id, &identity, &error)).await
        };
        if let Err(e) = recorded {
            log::error!(
                "Trajectory upload {upload_id}: recording that {} failed: {e:?}",
                trace.trace_id
            );
        }
        written = 0;
        outcomes[position] = storing_failed();
    }
    (outcomes, false)
}

/// Claims a trace, or says why it is not to be written.
async fn claim(
    pool: &PgPool,
    upload_id: Uuid,
    project_id: Uuid,
    identity: &str,
    trace: &ConvertedTrace,
) -> anyhow::Result<Option<Outcome>> {
    if let Err(error) = check_span_count(trace) {
        return Ok(Some(Outcome::Invalid { error }));
    }
    let trace_id = trace.trace_id;
    let claim = imports_db::claim_uploaded_item(
        pool,
        upload_id,
        project_id,
        identity,
        trace_id,
        trace.start_time,
    )
    .await?;
    Ok(match claim {
        UploadClaim::Claimed => None,
        UploadClaim::Held(ItemStatus::Copied) => Some(Outcome::AlreadyPresent { trace_id }),
        UploadClaim::Held(ItemStatus::Pending | ItemStatus::Copying) => {
            Some(Outcome::InProgress { trace_id })
        }
        UploadClaim::Held(ItemStatus::Failed) => Some(Outcome::Failed {
            error: format!(
                "An earlier upload did not finish, so trace {trace_id} may be incomplete"
            ),
        }),
    })
}

/// The spans are out, so a failure here must not read as one. But the sweep fails
/// an item left `copying`, and later uploads with it.
async fn mark_copied(pool: &PgPool, upload_id: Uuid, identity: &str, trace: &ConvertedTrace) {
    let marked = retried(|| {
        imports_db::mark_item_copied(
            pool,
            upload_id,
            identity,
            trace.span_count as i32,
            trace.start_time,
        )
    })
    .await;
    if let Err(e) = marked {
        log::warn!(
            "Trajectory upload {upload_id}: marking {} failed: {e:?}",
            trace.trace_id
        );
    }
}

fn storing_failed() -> Outcome {
    Outcome::Failed {
        error: "Storing the trajectory failed. Try again.".to_string(),
    }
}

fn check_span_count(trace: &ConvertedTrace) -> Result<(), String> {
    let max_spans = MAX_SPANS_PER_TRACE.get();
    if trace.span_count > max_spans {
        let what = match trace.turn_id {
            Some(_) => "turn",
            None => "trajectory",
        };
        return Err(format!(
            "the {what} converts to {} spans; at most {max_spans} are supported",
            trace.span_count
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn traces(span_counts: &[usize]) -> Vec<ConvertedTrace> {
        let trace = |&span_count| ConvertedTrace::with_span_count(span_count);
        span_counts.iter().map(trace).collect()
    }

    #[test]
    fn groups_take_every_trace_once_in_order() {
        let sizes = |counts: &[usize]| -> Vec<Vec<usize>> {
            groups(&traces(counts))
                .map(|group| group.iter().map(|trace| trace.span_count).collect())
                .collect()
        };
        let whole = GROUP_SPANS;
        assert_eq!(sizes(&[]), Vec::<Vec<usize>>::new());
        assert_eq!(sizes(&[1, 2, 3]), [vec![1, 2, 3]]);
        assert_eq!(
            sizes(&[whole - 1, 5, 1, whole * 9, 1]),
            [vec![whole - 1, 5], vec![1, whole * 9], vec![1]]
        );
    }
}
