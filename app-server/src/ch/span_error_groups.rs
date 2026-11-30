use anyhow::Result;
use clickhouse::Row;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::span_metrics::MinuteRange;

/// Failed spans of one error group in one minute of `span_error_groups_1m`.
#[derive(Row, Deserialize, Debug, Clone, PartialEq)]
pub struct ErrorGroupMinute {
    /// Start of the minute, unix seconds.
    pub minute: u32,
    pub fingerprint: u64,
    pub errors: u64,
}

/// What `span_error_groups` knows about one group.
#[derive(Row, Deserialize, Debug, Clone, PartialEq)]
pub struct ErrorGroupRow {
    pub fingerprint: u64,
    /// Unix seconds. The table forgets a group 45 days after it was last
    /// seen, so this is the first time within that memory.
    pub first_seen: u32,
    pub exception_type: String,
    /// A well-known provider failure (billing, rate_limit, auth, timeout) or empty.
    pub label: String,
    pub template: String,
}

/// The most failed spans an error group had in one window of one UTC day.
#[derive(Row, Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct ErrorGroupDailyPeak {
    pub fingerprint: u64,
    /// Days since the unix epoch.
    pub day: i64,
    pub peak: u64,
}

/// A day's peaks are read once and kept, so only the groups that matter are:
/// a peak of one is what a group without history is compared to anyway.
const MAX_DAILY_PEAKS: usize = 10_000;

/// Failed spans per minute and error group for one project over all `ranges`,
/// for every group or only for `fingerprints`.
pub async fn get_error_group_minutes(
    clickhouse: &clickhouse::Client,
    project_id: &Uuid,
    ranges: &[MinuteRange],
    fingerprints: Option<&[u64]>,
) -> Result<Vec<ErrorGroupMinute>> {
    if ranges.is_empty() || fingerprints.is_some_and(|f| f.is_empty()) {
        return Ok(vec![]);
    }

    let range_predicates =
        vec!["(minute >= toDateTime(?, 'UTC') AND minute < toDateTime(?, 'UTC'))"; ranges.len()]
            .join(" OR ");
    let only = fingerprints.map_or("", |_| " AND fingerprint IN ?");
    // Unmerged parts hold several rows per key, so the aggregates are required.
    let query_str = format!(
        "SELECT toUnixTimestamp(minute) AS minute,
                fingerprint,
                sum(errors) AS errors
         FROM span_error_groups_1m
         WHERE project_id = ? AND ({range_predicates}){only}
         GROUP BY minute, fingerprint
         ORDER BY minute, fingerprint"
    );

    let mut query = clickhouse.query(&query_str).bind(project_id);
    for range in ranges {
        query = query.bind(range.start).bind(range.end);
    }
    if let Some(fingerprints) = fingerprints {
        query = query.bind(fingerprints);
    }

    Ok(query.fetch_all::<ErrorGroupMinute>().await?)
}

/// The groups behind `fingerprints`. A fingerprint the table has forgotten is
/// absent from the result.
pub async fn get_error_groups(
    clickhouse: &clickhouse::Client,
    project_id: &Uuid,
    fingerprints: &[u64],
) -> Result<Vec<ErrorGroupRow>> {
    if fingerprints.is_empty() {
        return Ok(vec![]);
    }

    let rows = clickhouse
        .query(
            "SELECT fingerprint,
                    toUnixTimestamp(min(first_seen)) AS first_seen,
                    any(exception_type) AS exception_type,
                    any(label) AS label,
                    any(template) AS template
             FROM span_error_groups
             WHERE project_id = ? AND fingerprint IN ?
             GROUP BY fingerprint",
        )
        .bind(project_id)
        .bind(fingerprints)
        .fetch_all::<ErrorGroupRow>()
        .await?;

    Ok(rows)
}

/// For every UTC day in `[first_day, end_day)` and every error group, the
/// most failed spans in one window of `window_minutes`. Windows are aligned
/// to the unix epoch, and a group and day with a peak of one are left out.
pub async fn get_error_group_daily_peaks(
    clickhouse: &clickhouse::Client,
    project_id: &Uuid,
    window_minutes: u32,
    first_day: i64,
    end_day: i64,
) -> Result<Vec<ErrorGroupDailyPeak>> {
    let window_seconds = window_minutes as i64 * 60;
    let rows = clickhouse
        .query(
            "SELECT fingerprint,
                    toInt64(intDiv(window_start, 86400)) AS day,
                    max(window_errors) AS peak
             FROM (
                 SELECT fingerprint,
                        intDiv(toUnixTimestamp(minute), ?) * ? AS window_start,
                        sum(errors) AS window_errors
                 FROM span_error_groups_1m
                 WHERE project_id = ?
                   AND minute >= toDateTime(?, 'UTC') AND minute < toDateTime(?, 'UTC')
                 GROUP BY fingerprint, window_start
             )
             GROUP BY fingerprint, day
             HAVING peak > 1
             ORDER BY peak DESC, fingerprint, day
             LIMIT ?",
        )
        .bind(window_seconds)
        .bind(window_seconds)
        .bind(project_id)
        .bind(first_day * 86400)
        .bind(end_day * 86400)
        .bind(MAX_DAILY_PEAKS)
        .fetch_all::<ErrorGroupDailyPeak>()
        .await?;

    Ok(rows)
}
