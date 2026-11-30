//! ClickHouse reads for metric rules. Every due rule of a project shares one
//! scan of the span rollup, and its error-group rules share one of the error
//! groups.

use anyhow::Result;
use uuid::Uuid;

use crate::{
    cache::{
        Cache, CacheTrait,
        keys::{METRIC_ALERTS_ERROR_PEAKS_CACHE_KEY, METRIC_ALERTS_USUAL_CACHE_KEY},
    },
    ch::{
        span_error_groups::{
            ErrorGroupDailyPeak, get_error_group_daily_peaks, get_error_group_minutes,
            get_error_groups,
        },
        span_metrics::{MinuteRange, get_span_metrics, get_span_metrics_buckets},
    },
};

use super::{
    error_groups::{Days, ErrorGroup, ErrorGroups, day_of, history_days},
    rule::{Condition, Rule},
    series::{Minutes, Series, merge_ranges, ranges_of, window_of},
    usual::{self, Fit, FitKey, Usual},
};

/// The peaks and the usual ranges cover whole past days, so they are read once
/// per day. The key names the day, and the entry only has to outlive it.
const DAILY_READ_TTL_SECONDS: u64 = 26 * 60 * 60;
const SECONDS_PER_DAY: i64 = 86_400;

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
        .insert_with_ttl(&key, peaks.clone(), DAILY_READ_TTL_SECONDS)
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

/// Fits the usual range of `rule` for each of `days` from one read of the
/// rollup, in buckets of the rule's window.
pub async fn fetch_fits(
    clickhouse: &clickhouse::Client,
    project_id: &Uuid,
    rule: &Rule,
    days: Days,
) -> Result<Vec<(i64, Fit)>> {
    // One day more than the first fit uses, which tells a project that
    // started inside its history from one that is older.
    let range = MinuteRange {
        start: (days.start - usual::HISTORY_DAYS - 1) * SECONDS_PER_DAY,
        end: (days.end - 1) * SECONDS_PER_DAY,
    };
    let rows = get_span_metrics_buckets(clickhouse, project_id, rule.window.minutes, range).await?;
    let mut buckets = Series::default();
    buckets.add_rows(&rows);

    let fits = (days.start..days.end).map(|day| (day, usual::fit(rule, &buckets, day)));
    Ok(fits.collect())
}

/// The usual range `rule` is held against on `day`, fitted once per project,
/// day and whatever the fit depends on.
async fn cached_fit(
    clickhouse: &clickhouse::Client,
    cache: &Cache,
    project_id: &Uuid,
    rule: &Rule,
    day: i64,
) -> Result<Fit> {
    let fit_key = FitKey::of(rule);
    let key = format!(
        "{METRIC_ALERTS_USUAL_CACHE_KEY}:{project_id}:{}:{}:{}:{day}",
        fit_key.metric.name(),
        fit_key.window_minutes,
        fit_key.min_calls,
    );
    if let Some(fit) = cache.get::<Fit>(&key).await? {
        return Ok(fit);
    }
    let days = Days {
        start: day,
        end: day + 1,
    };
    let fits = fetch_fits(clickhouse, project_id, rule, days).await?;
    let fit = fits.into_iter().next().map(|(_, fit)| fit);
    let fit = fit.unwrap_or_default();
    cache
        .insert_with_ttl(&key, fit.clone(), DAILY_READ_TTL_SECONDS)
        .await?;
    Ok(fit)
}

/// The usual ranges the `unusual` rules among `rules` are held against at
/// `minute`. Nothing is read from ClickHouse once the day's fits are cached.
pub async fn fetch_usual_at(
    clickhouse: &clickhouse::Client,
    cache: &Cache,
    project_id: &Uuid,
    rules: &[&Rule],
    minute: i64,
) -> Result<Usual> {
    let day = day_of(minute);
    let mut usual = Usual::default();
    for rule in rules {
        if rule.condition != Condition::Unusual || usual.has(rule, day) {
            continue;
        }
        let fit = cached_fit(clickhouse, cache, project_id, rule, day).await?;
        usual.add(rule, day, fit);
    }
    Ok(usual)
}
