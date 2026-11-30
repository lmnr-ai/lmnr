//! ClickHouse reads for metric rules. Every due rule of a project shares one
//! scan of the span rollup, and its error-group rules share one of the error
//! groups.

use anyhow::Result;
use uuid::Uuid;

use crate::{
    cache::{Cache, CacheTrait, keys::METRIC_ALERTS_ERROR_PEAKS_CACHE_KEY},
    ch::{
        span_error_groups::{
            ErrorGroupDailyPeak, get_error_group_daily_peaks, get_error_group_minutes,
            get_error_groups,
        },
        span_metrics::{MinuteRange, get_span_metrics},
    },
};

use super::{
    error_groups::{Days, ErrorGroup, ErrorGroups, history_days},
    rule::{Condition, Rule},
    series::{Minutes, Series, merge_ranges, ranges_of, window_of},
};

/// The peaks cover whole past days, so they are read once per day. The key
/// names the day, and the entry only has to outlive it.
const ERROR_PEAKS_TTL_SECONDS: u64 = 26 * 60 * 60;

fn minute_ranges(ranges: Vec<Minutes>) -> Vec<MinuteRange> {
    merge_ranges(ranges)
        .into_iter()
        .map(|range| MinuteRange {
            start: range.start * 60,
            end: range.end * 60,
        })
        .collect()
}

/// Reads the rollup over `ranges` for one project.
pub async fn fetch_series(
    clickhouse: &clickhouse::Client,
    project_id: &Uuid,
    ranges: Vec<Minutes>,
) -> Result<Series> {
    let rows = get_span_metrics(clickhouse, project_id, &minute_ranges(ranges)).await?;

    let mut series = Series::default();
    series.add_rows(&rows);
    Ok(series)
}

/// Reads the failed spans per error group over `ranges`, and what each of
/// those groups is.
pub async fn fetch_error_groups(
    clickhouse: &clickhouse::Client,
    project_id: &Uuid,
    ranges: Vec<Minutes>,
) -> Result<ErrorGroups> {
    let rows =
        get_error_group_minutes(clickhouse, project_id, &minute_ranges(ranges), None).await?;

    let mut groups = ErrorGroups::default();
    groups.add_minutes(&rows);
    let known = get_error_groups(clickhouse, project_id, &groups.fingerprints()).await?;
    groups.add_groups(known);
    Ok(groups)
}

/// Reads the failed spans of the `muted` groups over `ranges`. The peaks that
/// say whether a muted group is escalating are added by the caller.
pub async fn fetch_muted_errors(
    clickhouse: &clickhouse::Client,
    project_id: &Uuid,
    muted: &[u64],
    ranges: Vec<Minutes>,
) -> Result<ErrorGroups> {
    let ranges = minute_ranges(ranges);
    let rows = get_error_group_minutes(clickhouse, project_id, &ranges, Some(muted)).await?;

    let mut groups = ErrorGroups::default();
    groups.add_minutes(&rows);
    Ok(groups)
}

/// What the rules over all failed spans among `rules` leave out at `minute`:
/// the muted groups' failed spans over the rules' ranges, and the cached peaks.
pub async fn fetch_muted_errors_at(
    clickhouse: &clickhouse::Client,
    cache: &Cache,
    project_id: &Uuid,
    muted: &[u64],
    rules: &[&Rule],
    minute: i64,
) -> Result<ErrorGroups> {
    let ranges = rules
        .iter()
        .flat_map(|rule| ranges_of(rule, minute))
        .collect();
    let mut groups = fetch_muted_errors(clickhouse, project_id, muted, ranges).await?;

    let mut windows: Vec<u32> = rules.iter().map(|rule| rule.window.minutes).collect();
    windows.sort_unstable();
    windows.dedup();
    for window_minutes in windows {
        let peaks =
            cached_error_peaks(clickhouse, cache, project_id, window_minutes, minute).await?;
        groups.add_peaks(window_minutes, &peaks);
    }
    Ok(groups)
}

/// One group by its key, for a message about a group that has no failed
/// spans in the window, such as a resolved incident.
pub async fn fetch_error_group(
    clickhouse: &clickhouse::Client,
    project_id: &Uuid,
    group: &str,
) -> Result<Option<ErrorGroup>> {
    let Ok(fingerprint) = group.parse::<u64>() else {
        return Ok(None);
    };
    let mut groups = ErrorGroups::default();
    groups.add_groups(get_error_groups(clickhouse, project_id, &[fingerprint]).await?);
    Ok(groups.get(group).cloned())
}

/// The busiest window of every error group on each of `days`.
pub async fn fetch_error_peaks(
    clickhouse: &clickhouse::Client,
    project_id: &Uuid,
    window_minutes: u32,
    days: Days,
) -> Result<Vec<ErrorGroupDailyPeak>> {
    get_error_group_daily_peaks(clickhouse, project_id, window_minutes, days.start, days.end).await
}

/// The peaks an `escalating` check at `minute` compares to, read from
/// ClickHouse once per project, window and day.
async fn cached_error_peaks(
    clickhouse: &clickhouse::Client,
    cache: &Cache,
    project_id: &Uuid,
    window_minutes: u32,
    minute: i64,
) -> Result<Vec<ErrorGroupDailyPeak>> {
    let days = history_days(minute);
    let key = format!(
        "{METRIC_ALERTS_ERROR_PEAKS_CACHE_KEY}:{project_id}:{window_minutes}:{}",
        days.end
    );
    if let Some(peaks) = cache.get::<Vec<ErrorGroupDailyPeak>>(&key).await? {
        return Ok(peaks);
    }
    let peaks = fetch_error_peaks(clickhouse, project_id, window_minutes, days).await?;
    cache
        .insert_with_ttl(&key, peaks.clone(), ERROR_PEAKS_TTL_SECONDS)
        .await?;
    Ok(peaks)
}

/// Everything the error-group rules among `rules` read for a check at
/// `minute`: one scan of their windows, and the cached peaks.
pub async fn fetch_error_groups_at(
    clickhouse: &clickhouse::Client,
    cache: &Cache,
    project_id: &Uuid,
    rules: &[&Rule],
    minute: i64,
) -> Result<ErrorGroups> {
    let ranges = rules.iter().map(|rule| window_of(rule, minute)).collect();
    let mut groups = fetch_error_groups(clickhouse, project_id, ranges).await?;

    let mut windows: Vec<u32> = rules
        .iter()
        .filter(|rule| rule.condition == Condition::Escalating)
        .map(|rule| rule.window.minutes)
        .collect();
    windows.sort_unstable();
    windows.dedup();
    for window_minutes in windows {
        let peaks =
            cached_error_peaks(clickhouse, cache, project_id, window_minutes, minute).await?;
        groups.add_peaks(window_minutes, &peaks);
    }
    Ok(groups)
}
