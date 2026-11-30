//! Replays a rule over recent history with the same grid, the same series
//! and the same engine the scheduler uses.

use chrono::{DateTime, Utc};
use serde::Serialize;
use uuid::Uuid;

use crate::env::metric_alerts::METRIC_ALERTS_SETTLE_MINUTES;

use super::{
    cadence::{check_interval_minutes, is_due},
    engine::{Level, Observation, State, TransitionKind, compared_value, evaluate, thresholds},
    error_groups::{Days, ErrorGroups, day_of, history_days},
    message::error_title,
    query::{fetch_error_groups, fetch_error_peaks, fetch_fits, fetch_muted_errors, fetch_series},
    rule::{Condition, Direction, MAX_GROUPS, Rule},
    series::{Minutes, Series, is_checked, observe, ranges_of, window_of},
};

pub const MAX_PREVIEW_HOURS: i64 = 7 * 24;
/// Points returned per group. Longer replays keep the most extreme value of
/// each stretch, so a spike stays visible, and always the newest point.
const MAX_POINTS: usize = 600;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Point {
    pub at: DateTime<Utc>,
    /// The number held against the thresholds, with an empty window read as
    /// zero. `None` only when a relative condition has nothing to compare to.
    pub value: Option<f64>,
    /// The first alerting threshold at this check, for an `unusual` rule
    /// whose thresholds move with the time of day.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub threshold: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TransitionPreview {
    pub kind: TransitionKind,
    pub level: Level,
    pub at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IncidentPreview {
    pub opened_at: DateTime<Utc>,
    pub resolved_at: Option<DateTime<Utc>>,
    pub peak_level: Level,
    pub peak_value: f64,
    pub transitions: Vec<TransitionPreview>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GroupPreview {
    pub group: String,
    /// What to call the group when `group` is the key of an error group.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub points: Vec<Point>,
    pub incidents: Vec<IncidentPreview>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    pub check_interval_minutes: i64,
    /// Longest time from the value crossing a threshold to the alert: a full
    /// interval may pass before the first breaching check.
    pub fires_after_minutes: i64,
    /// Incidents opened or reopened in the replayed range.
    pub fired_count: usize,
    pub groups: Vec<GroupPreview>,
}

/// The chart draws a window without data as zero, whatever the rule's
/// `onNoData` does with it, so a quiet stretch is a flat line and not a hole.
/// A relative rule with nothing now and nothing before is quiet too; with
/// something now and nothing before it has no percentage, so it stays a hole.
fn point_of(rule: &Rule, observation: &Observation) -> Point {
    let value = observation.value.unwrap_or(0.0);
    let quiet = value == 0.0 && observation.baseline.unwrap_or(0.0) == 0.0;
    let filled = Observation {
        value: Some(value),
        ..observation.clone()
    };
    let moving = rule.condition == Condition::Unusual && observation.baseline.is_some();
    Point {
        at: observation.at,
        value: if quiet {
            Some(0.0)
        } else {
            compared_value(rule, &filled)
        },
        threshold: match moving {
            true => thresholds(rule, observation.baseline).of(Level::Warning),
            false => None,
        },
    }
}

fn more_extreme(rule: &Rule, candidate: &Point, current: &Point) -> bool {
    match (candidate.value, current.value) {
        (Some(candidate), Some(current)) => match rule.direction {
            Direction::Above => candidate > current,
            Direction::Below => candidate < current,
        },
        (Some(_), None) => true,
        _ => false,
    }
}

fn downsample(rule: &Rule, mut points: Vec<Point>) -> Vec<Point> {
    if points.len() <= MAX_POINTS {
        return points;
    }
    // The newest point is kept as it is, so the chart ends at the latest check.
    let newest = points.pop();
    let stride = points.len().div_ceil(MAX_POINTS - 1).max(1);
    let mut sampled: Vec<Point> = Vec::with_capacity(MAX_POINTS);
    for (index, point) in points.into_iter().enumerate() {
        match sampled.last_mut() {
            Some(last) if index % stride != 0 => {
                if more_extreme(rule, &point, last) {
                    *last = point;
                }
            }
            _ => sampled.push(point),
        }
    }
    sampled.extend(newest);
    sampled
}

/// Replays one group over `minutes`, the window ends of its checks. `newest`
/// is the latest settled minute: when the last check is older, the window
/// ending there is plotted too, without being evaluated, so the chart does not
/// trail the data by up to a check interval.
pub fn replay(
    rule: &Rule,
    series: &Series,
    group: Option<&str>,
    minutes: &[i64],
    newest: i64,
) -> GroupPreview {
    let mut state = State::default();
    let mut points = Vec::with_capacity(minutes.len());
    let mut incidents: Vec<IncidentPreview> = Vec::new();

    for minute in minutes {
        let observation = observe(rule, series, group, *minute);
        points.push(point_of(rule, &observation));
        if !is_checked(rule, series, group, *minute, &state, &observation) {
            continue;
        }
        let transition = evaluate(rule, &mut state, &observation);

        if let (Some(transition), Some(incident)) = (&transition, &state.incident) {
            if transition.kind == TransitionKind::Opened {
                incidents.push(IncidentPreview {
                    opened_at: incident.opened_at,
                    resolved_at: None,
                    peak_level: incident.peak_level,
                    peak_value: incident.peak_value,
                    transitions: Vec::new(),
                });
            }
            if let (Some(last), true) = (
                incidents.last_mut(),
                transition.kind != TransitionKind::Reminder,
            ) {
                last.resolved_at = incident.resolved_at;
                last.transitions.push(TransitionPreview {
                    kind: transition.kind,
                    level: transition.to,
                    at: transition.at,
                });
            }
        }
        if let (Some(last), Some(incident)) = (incidents.last_mut(), &state.incident) {
            last.peak_level = incident.peak_level;
            last.peak_value = incident.peak_value;
        }
    }
    if minutes.last().is_some_and(|last| *last < newest) {
        let observation = observe(rule, series, group, newest);
        points.push(point_of(rule, &observation));
    }

    let error_group = group.and_then(|group| series.error_groups.get(group));
    GroupPreview {
        group: group.unwrap_or_default().to_string(),
        title: error_group.map(error_title),
        points: downsample(rule, points),
        incidents,
    }
}

/// The window ends a rule is checked at during the `hours` before `newest`.
fn check_minutes(alert_id: &Uuid, interval_minutes: i64, hours: i64, newest: i64) -> Vec<i64> {
    (newest - hours * 60..=newest)
        .filter(|minute| is_due(alert_id, interval_minutes, *minute))
        .collect()
}

/// Reads the error groups a replay over `range` needs: their failed spans,
/// and for `escalating` the peaks of every day a check in the range compares to.
async fn error_group_series(
    clickhouse: &clickhouse::Client,
    project_id: &Uuid,
    rule: &Rule,
    range: Minutes,
) -> anyhow::Result<Series> {
    let mut series = Series::default();
    series.error_groups = fetch_error_groups(clickhouse, project_id, vec![range]).await?;
    if rule.condition == Condition::Escalating {
        let days = Days {
            start: history_days(range.start).start,
            end: history_days(range.end).end,
        };
        let peaks = fetch_error_peaks(clickhouse, project_id, rule.window.minutes, days).await?;
        series.error_groups.add_peaks(rule.window.minutes, &peaks);
    }
    Ok(series)
}

/// Reads the muted groups a replay of a rule over all failed spans leaves
/// out, with the peaks of every day a check in `checked` compares them to.
async fn muted_error_series(
    clickhouse: &clickhouse::Client,
    project_id: &Uuid,
    rule: &Rule,
    muted: &[u64],
    ranges: Vec<Minutes>,
    checked: Minutes,
) -> anyhow::Result<ErrorGroups> {
    let mut groups = fetch_muted_errors(clickhouse, project_id, muted, ranges).await?;
    let days = Days {
        start: history_days(checked.start).start,
        end: history_days(checked.end).end,
    };
    let peaks = fetch_error_peaks(clickhouse, project_id, rule.window.minutes, days).await?;
    groups.add_peaks(rule.window.minutes, &peaks);
    Ok(groups)
}

/// Replays `rule` over the last `hours`. `alert_id` picks the same check grid
/// the scheduler uses for a saved rule. `muted` are the project's muted error
/// groups as they are now: the replay reads them as muted all along.
pub async fn preview(
    clickhouse: &clickhouse::Client,
    project_id: &Uuid,
    rule: &Rule,
    alert_id: &Uuid,
    hours: i64,
    muted: &[u64],
) -> anyhow::Result<Preview> {
    // Snooze and mute only stop messages, and a preview sends none.
    let mut rule = rule.clone();
    rule.snoozed_until = None;
    rule.disabled = false;

    let interval = check_interval_minutes(&rule);
    let newest = Utc::now().timestamp().div_euclid(60) - METRIC_ALERTS_SETTLE_MINUTES.get();
    let hours = hours.clamp(1, MAX_PREVIEW_HOURS);
    let minutes = check_minutes(alert_id, interval, hours, newest);
    let Some(first) = minutes.first().copied() else {
        anyhow::bail!("No checks in the preview range");
    };

    let whole_range = Minutes {
        start: window_of(&rule, first).start,
        end: newest,
    };
    let (series, split) = if rule.splits_by_error_group() {
        let mut series = error_group_series(clickhouse, project_id, &rule, whole_range).await?;
        series.error_groups.set_muted(muted);
        let candidates = series.error_groups.candidates(&rule, whole_range);
        (series, Some(candidates))
    } else {
        let plotted = minutes.iter().chain([&newest]);
        let ranges: Vec<Minutes> = plotted.flat_map(|m| ranges_of(&rule, *m)).collect();
        let mut series = fetch_series(clickhouse, project_id, ranges.clone()).await?;
        if rule.condition == Condition::Unusual {
            // One fit per day of the replay, each from the days before it, as
            // the scheduler would have made them.
            let days = Days {
                start: day_of(first),
                end: day_of(newest) + 1,
            };
            for (day, fit) in fetch_fits(clickhouse, project_id, &rule, days).await? {
                series.usual.add(&rule, day, fit);
            }
        }
        if rule.metric.counts_failed_spans() && !muted.is_empty() {
            series.muted_errors =
                muted_error_series(clickhouse, project_id, &rule, muted, ranges, whole_range)
                    .await?;
        }
        let models = rule.group_by.map(|_| series.top_models(&rule, whole_range));
        (series, models)
    };

    let mut groups: Vec<GroupPreview> = match split {
        None => vec![replay(&rule, &series, None, &minutes, newest)],
        Some(split) => split
            .iter()
            .map(|group| replay(&rule, &series, Some(group), &minutes, newest))
            .collect(),
    };

    let fired_count = groups
        .iter()
        .flat_map(|group| &group.incidents)
        .flat_map(|incident| &incident.transitions)
        .filter(|t| matches!(t.kind, TransitionKind::Opened | TransitionKind::Reopened))
        .count();
    // A project can have hundreds of error groups. The charts show the ones
    // that alerted, then the busiest; the count above covers all of them.
    groups.sort_by_key(|group| group.incidents.is_empty());
    groups.truncate(MAX_GROUPS);

    Ok(Preview {
        check_interval_minutes: interval,
        fires_after_minutes: interval * rule.checks_in_a_row as i64,
        fired_count,
        groups,
    })
}
