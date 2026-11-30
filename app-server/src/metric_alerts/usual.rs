//! What is usual for a metric at a time of day, learned from the project's own
//! history. A fit covers one UTC day: it is made once from window-sized
//! buckets of the days before, and every check of that day reads it.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::{
    error_groups::day_of,
    rule::{Direction, Metric, Rule},
    series::{Minutes, Series, measure, window_of},
};

const MINUTES_PER_DAY: i64 = 1440;
const HOURS: usize = 24;
/// Days of history a fit reads, and the fewest it needs: with less, an
/// `unusual` rule is held against its own thresholds alone.
pub const HISTORY_DAYS: i64 = 28;
const MIN_HISTORY_DAYS: i64 = 7;
/// Buckets an hour needs before it has a usual range.
const MIN_SAMPLES: usize = 7;
/// The usual range leaves out the lowest and the highest 5% of the buckets.
const LOW_QUANTILE: f64 = 0.05;
const HIGH_QUANTILE: f64 = 0.95;

/// Hours are kept three times: over every day, over Monday to Friday, and over
/// the weekend. Days are UTC days. One more slot holds every bucket whatever
/// its hour, for a project with too few calls to learn its hours.
const EVERY_DAY: usize = 0;
const WEEKDAY: usize = 1;
const WEEKEND: usize = 2;
const ANY_TIME: usize = 3 * HOURS;
const SLOTS: usize = ANY_TIME + 1;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Range {
    pub low: f64,
    pub high: f64,
}

/// What a fit depends on. Rules that agree on these share one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FitKey {
    pub metric: Metric,
    pub window_minutes: u32,
    /// Zero for a metric that is checked whatever the volume.
    pub min_calls: u64,
}

impl FitKey {
    pub fn of(rule: &Rule) -> FitKey {
        FitKey {
            metric: rule.metric,
            window_minutes: rule.window.minutes,
            min_calls: match rule.metric.needs_min_calls() {
                true => rule.min_calls,
                false => 0,
            },
        }
    }
}

/// The usual range per kind of day and hour. Empty without enough history.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Fit {
    /// `None` for a slot with too few buckets.
    slots: Vec<Option<Range>>,
}

fn hour_of(minute: i64) -> usize {
    (minute.rem_euclid(MINUTES_PER_DAY) / 60) as usize
}

fn kind_of_day(minute: i64) -> usize {
    // Day zero of the unix epoch was a Thursday. Sunday is 0 here.
    match (day_of(minute) + 4).rem_euclid(7) {
        0 | 6 => WEEKEND,
        _ => WEEKDAY,
    }
}

/// The value at `quantile` of sorted `values`, between two of them when it
/// falls there.
fn quantile(values: &[f64], quantile: f64) -> f64 {
    let position = quantile * (values.len() - 1) as f64;
    let below = values[position.floor() as usize];
    let above = values[position.ceil() as usize];
    below + (above - below) * position.fract()
}

fn range_of(mut samples: Vec<f64>) -> Option<Range> {
    if samples.len() < MIN_SAMPLES {
        return None;
    }
    samples.sort_by(f64::total_cmp);
    Some(Range {
        low: quantile(&samples, LOW_QUANTILE),
        high: quantile(&samples, HIGH_QUANTILE),
    })
}

/// What a check of `window` would have measured. A bucket without spans is a
/// zero for a count and nothing for a rate, and neither is a rate over fewer
/// calls than the rule checks.
fn sample(rule: &Rule, buckets: &Series, window: Minutes) -> Option<f64> {
    let measured = measure(rule, buckets, None, window, window.end);
    match measured.value {
        Some(_) if rule.metric.needs_min_calls() && measured.volume < rule.min_calls => None,
        Some(value) => Some(value),
        None => rule.metric.is_sum().then_some(0.0),
    }
}

/// Fits the usual range of `rule` for the checks of UTC `day`, from `buckets`
/// of the rule's window over the `HISTORY_DAYS` before it.
pub fn fit(rule: &Rule, buckets: &Series, day: i64) -> Fit {
    let width = rule.window.minutes as i64;
    let end = day * MINUTES_PER_DAY;
    let oldest = (day - HISTORY_DAYS) * MINUTES_PER_DAY;
    // The preview fits several days from one read, so `buckets` can go on past `end`.
    let start = match buckets.first_minute().filter(|first| *first < end) {
        // The day a project starts on is partial, and the days before it are
        // not quiet days, so the history starts the day after.
        Some(first) => oldest.max((day_of(first) + 1) * MINUTES_PER_DAY),
        // Nothing at all is a history of silence, not a short one: a project
        // that stopped a month ago must not go back to its fixed thresholds.
        None => oldest,
    };
    if end - start < MIN_HISTORY_DAYS * MINUTES_PER_DAY {
        return Fit::default();
    }

    let mut samples: Vec<Vec<f64>> = vec![Vec::new(); SLOTS];
    for bucket in (start..end).step_by(width as usize) {
        let window = Minutes {
            start: bucket,
            end: bucket + width,
        };
        let Some(value) = sample(rule, buckets, window) else {
            continue;
        };
        let hour = hour_of(bucket);
        samples[EVERY_DAY * HOURS + hour].push(value);
        samples[kind_of_day(bucket) * HOURS + hour].push(value);
        samples[ANY_TIME].push(value);
    }
    Fit {
        slots: samples.into_iter().map(range_of).collect(),
    }
}

impl Fit {
    fn slot(&self, kind: usize, hour: usize) -> Option<Range> {
        self.slots.get(kind * HOURS + hour).copied().flatten()
    }

    /// The usual range at `minute` for a window of `width` minutes: that of
    /// the hour on its kind of day, of the hour on every day while those are
    /// too few, or of any time. A window of a day has no time of day.
    fn at(&self, width: i64, minute: i64) -> Option<Range> {
        let any_time = self.slots.get(ANY_TIME).copied().flatten();
        if width >= MINUTES_PER_DAY {
            return any_time;
        }
        let hour = hour_of(minute);
        self.slot(kind_of_day(minute), hour)
            .or(self.slot(EVERY_DAY, hour))
            .or(any_time)
    }

    /// The usual range of `window`. A window that crosses an hour is allowed
    /// what either hour is.
    pub fn range(&self, window: Minutes) -> Option<Range> {
        let width = window.end - window.start;
        let first = self.at(width, window.start)?;
        let last = self.at(width, window.end - 1)?;
        Some(Range {
            low: first.low.min(last.low),
            high: first.high.max(last.high),
        })
    }
}

/// The fits read for a project, by what they depend on and their UTC day.
#[derive(Debug, Clone, Default)]
pub struct Usual {
    fits: HashMap<(FitKey, i64), Fit>,
}

impl Usual {
    pub fn add(&mut self, rule: &Rule, day: i64, fit: Fit) {
        self.fits.insert((FitKey::of(rule), day), fit);
    }

    pub fn has(&self, rule: &Rule, day: i64) -> bool {
        self.fits.contains_key(&(FitKey::of(rule), day))
    }

    /// The edge of the usual range on the rule's alerting side for the check
    /// ending at `end`. `None` without a fit, or without enough history.
    pub fn edge(&self, rule: &Rule, end: i64) -> Option<f64> {
        let fit = self.fits.get(&(FitKey::of(rule), day_of(end)))?;
        let range = fit.range(window_of(rule, end))?;
        Some(match rule.direction {
            Direction::Above => range.high,
            Direction::Below => range.low,
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::ch::span_metrics::SpanMetricsMinute;

    const DAY: i64 = MINUTES_PER_DAY;
    /// A Monday: day 20,003 of the unix epoch.
    const TODAY: i64 = 20_003;

    fn rule(fields: Value) -> Rule {
        let mut rule = json!({
            "metric": "span_count",
            "window": { "minutes": 60 },
            "condition": { "type": "unusual" },
            "warning": 100
        });
        if let (Some(rule), Some(fields)) = (rule.as_object_mut(), fields.as_object()) {
            rule.extend(fields.clone());
        }
        Rule::parse(&rule).unwrap()
    }

    fn bucket(minute: i64, spans: u64, llm_calls: u64, llm_errors: u64) -> SpanMetricsMinute {
        SpanMetricsMinute {
            minute: (minute * 60) as u32,
            model: String::new(),
            span_count: spans,
            span_errors: 0,
            total_cost: 0.0,
            input_tokens: 0,
            output_tokens: 0,
            total_tokens: 0,
            llm_calls,
            llm_errors,
            llm_calls_no_cost: 0,
            llm_calls_no_tokens: 0,
            llm_latency_buckets: vec![],
        }
    }

    /// Hourly buckets for `days` before today: `spans(day, hour)` in each.
    fn history(days: i64, spans: impl Fn(i64, i64) -> u64) -> Series {
        let mut rows = Vec::new();
        for day in TODAY - days..TODAY {
            for hour in 0..24 {
                let count = spans(day, hour);
                if count > 0 {
                    rows.push(bucket(day * DAY + hour * 60, count, 0, 0));
                }
            }
        }
        let mut series = Series::default();
        series.add_rows(&rows);
        series
    }

    fn usual(rule: &Rule, buckets: &Series) -> Usual {
        let mut usual = Usual::default();
        usual.add(rule, TODAY, fit(rule, buckets, TODAY));
        usual
    }

    #[test]
    fn the_usual_range_follows_the_hour_of_the_day() {
        // Busy from 9 to 17, between 91 and 110 spans an hour, and silent at night.
        let buckets = history(29, |day, hour| match hour {
            9..17 => 91 + (day % 20) as u64,
            _ => 0,
        });
        let above = rule(json!({}));
        let usual_above = usual(&above, &buckets);
        let noon = TODAY * DAY + 13 * 60;
        let night = TODAY * DAY + 4 * 60;

        let high = usual_above.edge(&above, noon).unwrap();
        assert!((105.0..=110.0).contains(&high), "{high}");
        assert_eq!(usual_above.edge(&above, night), Some(0.0));

        let below = rule(json!({ "direction": "below", "warning": 1 }));
        let usual_below = usual(&below, &buckets);
        let low = usual_below.edge(&below, noon).unwrap();
        assert!((91.0..=95.0).contains(&low), "{low}");
        // A window from 16:30 to 17:30 is allowed the silence of the evening.
        assert_eq!(
            usual_below.edge(&below, TODAY * DAY + 17 * 60 + 30),
            Some(0.0)
        );
        // Another day has no fit, so the rule's own thresholds apply.
        assert_eq!(usual_below.edge(&below, noon + DAY), None);
    }

    #[test]
    fn weekends_have_their_own_range_once_there_are_enough_of_them() {
        // 100 spans an hour from Monday to Friday, none on the weekend.
        let spans = |day: i64, _| match (day + 4).rem_euclid(7) {
            0 | 6 => 0,
            _ => 100,
        };
        let below = rule(json!({ "direction": "below", "warning": 1 }));
        let monday = TODAY * DAY + 13 * 60;
        let saturday = monday - 2 * DAY;

        let month = history(29, spans);
        let fit_of_month = fit(&below, &month, TODAY);
        let at = |fit: &Fit, minute: i64| {
            let window = window_of(&below, minute);
            fit.range(window).map(|range| range.low)
        };
        assert_eq!(at(&fit_of_month, monday), Some(100.0));
        assert_eq!(at(&fit_of_month, saturday), Some(0.0));

        // Ten days hold two weekends: too few hours to tell them apart, so
        // every day shares one range, and its low end is the silent weekend.
        let ten_days = history(11, spans);
        let fit_of_ten_days = fit(&below, &ten_days, TODAY);
        assert_eq!(at(&fit_of_ten_days, saturday), Some(0.0));
        assert_eq!(at(&fit_of_ten_days, monday), Some(0.0));
    }

    #[test]
    fn less_than_a_week_of_history_has_no_usual_range() {
        let above = rule(json!({}));
        // The first day is partial, so seven days of data are six whole ones.
        let short = history(7, |_, _| 100);
        let enough = history(8, |_, _| 100);
        assert_eq!(fit(&above, &short, TODAY), Fit::default());
        assert_eq!(usual(&above, &short).edge(&above, TODAY * DAY + 60), None);
        // No span in the whole history is a month of silence.
        let silent = usual(&above, &Series::default());
        assert_eq!(silent.edge(&above, TODAY * DAY + 60), Some(0.0));
        // So is a day before the project's first span.
        let early = TODAY - 9;
        assert_eq!(
            fit(&above, &enough, early),
            fit(&above, &Series::default(), early)
        );

        assert_eq!(
            usual(&above, &enough).edge(&above, TODAY * DAY + 60),
            Some(100.0)
        );
    }

    #[test]
    fn a_rate_is_learned_only_from_buckets_with_enough_calls() {
        let rate = rule(json!({ "metric": "llm_error_rate", "warning": 5, "minCalls": 50 }));
        let noon = |day: i64| bucket(day * DAY + 12 * 60, 100, 100, 10);
        let series = |rows: &[SpanMetricsMinute]| {
            let mut buckets = Series::default();
            buckets.add_rows(rows);
            buckets
        };
        // 10% of 100 calls fail at noon. At 13:00 all of 5 calls do, which
        // is too few to say anything.
        let rows: Vec<_> = (TODAY - 29..TODAY)
            .flat_map(|day| [noon(day), bucket(day * DAY + 13 * 60, 5, 5, 5)])
            .collect();
        let month = usual(&rate, &series(&rows));
        assert_eq!(month.edge(&rate, TODAY * DAY + 13 * 60), Some(10.0));
        // An hour that never has enough calls takes the range of any time.
        assert_eq!(month.edge(&rate, TODAY * DAY + 14 * 60), Some(10.0));
        assert_eq!(month.edge(&rate, TODAY * DAY + 3 * 60), Some(10.0));

        // Six busy hours in two weeks are too few for any range.
        let mut rows: Vec<_> = (1..=6).map(|back| noon(TODAY - 2 * back)).collect();
        rows.push(bucket((TODAY - 15) * DAY, 5, 5, 0));
        let sparse = series(&rows);
        assert_eq!(
            usual(&rate, &sparse).edge(&rate, TODAY * DAY + 13 * 60),
            None
        );
    }

    #[test]
    fn rules_with_the_same_metric_and_window_share_a_fit() {
        let warning = rule(json!({}));
        let critical = rule(json!({ "warning": null, "critical": 500, "checksInARow": 1 }));
        assert_eq!(FitKey::of(&warning), FitKey::of(&critical));
        let shorter = rule(json!({ "window": { "minutes": 15 } }));
        assert_ne!(FitKey::of(&warning), FitKey::of(&shorter));
    }
}
