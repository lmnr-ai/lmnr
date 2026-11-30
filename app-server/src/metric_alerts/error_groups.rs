//! Failed spans per error group and the two conditions read from them: `new`
//! and `escalating`. Pure, like `series`: the scheduler and the preview check
//! a group the same way.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::ch::span_error_groups::{ErrorGroupDailyPeak, ErrorGroupMinute, ErrorGroupRow};

use super::{
    engine::{Observation, State, breaches},
    rule::{Condition, MAX_GROUPS, Rule},
    series::{Minutes, time_of, window_of},
};

const MINUTES_PER_DAY: i64 = 1440;
/// A group is new on the UTC day it is first seen and on the day after. From
/// then on it is compared to its own history.
const NEW_FOR_DAYS: i64 = 1;
/// How many days of its own history an older group is compared to.
pub const HISTORY_DAYS: i64 = 7;
/// A muted group counts again while its window is this far above its busiest
/// window of the days before, the defaults of the "Error escalating" template.
const MUTE_ENDS_AT_PERCENT: f64 = 300.0;
const MUTE_ENDS_AT_CHANGE: f64 = 20.0;
/// Groups a preview follows. Past that, the quieter ones are left out.
const MAX_REPLAYED_GROUPS: usize = 500;

/// Half-open range of UTC days, counted from the unix epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Days {
    pub start: i64,
    pub end: i64,
}

fn day_of(minute: i64) -> i64 {
    minute.div_euclid(MINUTES_PER_DAY)
}

/// The days an `escalating` check at `minute` compares a group to. They end
/// where a group stops being new, and they are whole days, so they are read
/// once a day. Today and yesterday are left out: a burst does not become its
/// own baseline while it lasts.
pub fn history_days(minute: i64) -> Days {
    let end = day_of(minute) - NEW_FOR_DAYS;
    Days {
        start: end - HISTORY_DAYS,
        end,
    }
}

/// The key of an error group in `metric_alert_states.group_key`.
pub fn group_key(fingerprint: u64) -> String {
    fingerprint.to_string()
}

#[derive(Debug, Clone, PartialEq)]
pub struct ErrorGroup {
    /// Unix minute.
    pub first_seen: i64,
    pub exception_type: String,
    /// A well-known provider failure (billing, rate_limit, auth, timeout) or empty.
    pub label: String,
    pub template: String,
}

/// What a project's error-group rules read: failed spans per group and
/// minute, what each group is, and how busy each group was on past days.
#[derive(Debug, Clone, Default)]
pub struct ErrorGroups {
    /// By group and unix minute. A group's minutes are sparse.
    errors: HashMap<String, BTreeMap<i64, u64>>,
    groups: HashMap<String, ErrorGroup>,
    /// By window length in minutes, group and UTC day: the most failed spans
    /// the group had in one window of that day.
    peaks: HashMap<u32, HashMap<String, BTreeMap<i64, u64>>>,
    /// Groups the project muted until they escalate.
    muted: HashSet<String>,
}

impl ErrorGroups {
    pub fn add_minutes(&mut self, rows: &[ErrorGroupMinute]) {
        for row in rows {
            *self
                .errors
                .entry(group_key(row.fingerprint))
                .or_default()
                .entry(row.minute as i64 / 60)
                .or_default() += row.errors;
        }
    }

    pub fn add_groups(&mut self, rows: Vec<ErrorGroupRow>) {
        for row in rows {
            let group = ErrorGroup {
                first_seen: row.first_seen as i64 / 60,
                exception_type: row.exception_type,
                label: row.label,
                template: row.template,
            };
            self.groups.insert(group_key(row.fingerprint), group);
        }
    }

    pub fn add_peaks(&mut self, window_minutes: u32, rows: &[ErrorGroupDailyPeak]) {
        let peaks = self.peaks.entry(window_minutes).or_default();
        for row in rows {
            peaks
                .entry(group_key(row.fingerprint))
                .or_default()
                .insert(row.day, row.peak);
        }
    }

    pub fn set_muted(&mut self, fingerprints: &[u64]) {
        self.muted = fingerprints.iter().map(|f| group_key(*f)).collect();
    }

    pub fn get(&self, group: &str) -> Option<&ErrorGroup> {
        self.groups.get(group)
    }

    /// The groups with failed spans in the minutes that were read.
    pub fn fingerprints(&self) -> Vec<u64> {
        self.errors
            .keys()
            .filter_map(|group| group.parse().ok())
            .collect()
    }

    fn errors_in(&self, group: &str, window: Minutes) -> u64 {
        self.errors
            .get(group)
            .map(|minutes| {
                minutes
                    .range(window.start..window.end)
                    .map(|(_, n)| n)
                    .sum()
            })
            .unwrap_or(0)
    }

    /// The group's busiest window in the days before, and one for a group
    /// that was silent then: coming back counts as growing from one.
    fn busiest_before(&self, rule: &Rule, group: &str, minute: i64) -> f64 {
        let days = history_days(minute);
        self.peaks
            .get(&rule.window.minutes)
            .and_then(|groups| groups.get(group))
            .and_then(|peaks| {
                peaks
                    .range(days.start..days.end)
                    .map(|(_, peak)| *peak)
                    .max()
            })
            .unwrap_or(0)
            .max(1) as f64
    }

    pub fn observe(&self, rule: &Rule, group: &str, end: i64) -> Observation {
        let errors = self.errors_in(group, window_of(rule, end));
        let baseline = match rule.condition {
            Condition::Escalating => Some(self.busiest_before(rule, group, end)),
            _ => None,
        };
        Observation {
            at: time_of(end),
            value: Some(errors as f64),
            baseline,
            volume: errors,
        }
    }

    /// Whether the rule's condition applies to the group at `minute`: `new`
    /// to a group first seen today or yesterday, `escalating` to an older one.
    /// So a group is never under both at once.
    fn can_open(&self, rule: &Rule, group: &str, minute: i64) -> bool {
        let Some(first_seen) = self.groups.get(group).map(|g| g.first_seen) else {
            return false;
        };
        let is_new = day_of(first_seen) >= day_of(minute) - NEW_FOR_DAYS;
        match rule.condition {
            Condition::New => is_new && first_seen <= minute && !self.muted.contains(group),
            Condition::Escalating => !is_new,
            _ => false,
        }
    }

    /// Whether a group is checked at `minute`: while it has an incident or a
    /// streak, and when this check alone could start one. A project can have
    /// thousands of groups that never alert, and they get no state.
    pub fn is_checked(
        &self,
        rule: &Rule,
        group: &str,
        minute: i64,
        state: &State,
        observation: &Observation,
    ) -> bool {
        state.is_active() || (self.can_open(rule, group, minute) && breaches(rule, observation))
    }

    /// Failed spans in `range` of the groups that are at their usual level in
    /// the rule's window ending at `end`. Read on the muted groups of a
    /// project: this is what a rule over all failed spans leaves out. A group
    /// far above its own history is not in it, so it counts again, in the
    /// window and in the earlier window a change rule compares to.
    pub fn quiet_errors(&self, rule: &Rule, end: i64, range: Minutes) -> u64 {
        let window = window_of(rule, end);
        self.errors
            .keys()
            .filter(|group| {
                let errors = self.errors_in(group, window) as f64;
                let busiest = self.busiest_before(rule, group, end);
                let escalating = errors > busiest * MUTE_ENDS_AT_PERCENT / 100.0
                    && errors - busiest >= MUTE_ENDS_AT_CHANGE;
                !escalating
            })
            .map(|group| self.errors_in(group, range))
            .sum()
    }

    /// The groups a rule checks at `minute`: every active one, and the
    /// `MAX_GROUPS` with the most failed spans among those that could alert.
    pub fn checked(
        &self,
        rule: &Rule,
        minute: i64,
        states: &HashMap<String, State>,
    ) -> Vec<String> {
        let is_active = |group: &str| states.get(group).is_some_and(State::is_active);
        let mut active: Vec<&str> = states.keys().map(String::as_str).collect();
        active.retain(|group| is_active(group));
        active.sort();

        let mut opening: Vec<(&str, f64)> = self
            .errors
            .keys()
            .map(String::as_str)
            .filter(|group| !is_active(group) && self.can_open(rule, group, minute))
            .filter_map(|group| {
                let observation = self.observe(rule, group, minute);
                breaches(rule, &observation).then(|| (group, observation.value.unwrap_or(0.0)))
            })
            .collect();
        opening.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(b.0)));
        opening.truncate(MAX_GROUPS);

        active
            .into_iter()
            .chain(opening.into_iter().map(|(group, _)| group))
            .map(str::to_string)
            .collect()
    }

    /// Whether the rule's condition applies to the group at some check of
    /// `range`, see `can_open`.
    fn can_open_within(&self, rule: &Rule, group: &str, range: Minutes) -> bool {
        let Some(first_seen) = self.groups.get(group).map(|g| g.first_seen) else {
            return false;
        };
        match rule.condition {
            Condition::New => {
                day_of(first_seen) >= day_of(range.start) - NEW_FOR_DAYS
                    && first_seen <= range.end
                    && !self.muted.contains(group)
            }
            Condition::Escalating => day_of(first_seen) < day_of(range.end) - NEW_FOR_DAYS,
            _ => false,
        }
    }

    /// The groups a replay over `range` has to follow, busiest first: the ones
    /// with enough failed spans in the whole range to alert in one window, and
    /// of an age the condition applies to. Without the age, the older groups
    /// of a busy project take every place of a `new` rule's replay.
    pub fn candidates(&self, rule: &Rule, range: Minutes) -> Vec<String> {
        let first_threshold = rule.warning.or(rule.critical).unwrap_or(0.0);
        let needed = match rule.condition {
            // A baseline is at least one, so the percentage is at most 100 times the count.
            Condition::Escalating => rule.min_change.unwrap_or(0.0).max(first_threshold / 100.0),
            _ => first_threshold,
        };
        let mut ranked: Vec<(&str, u64)> = self
            .errors
            .keys()
            .map(|group| (group.as_str(), self.errors_in(group, range)))
            .filter(|(group, errors)| {
                *errors as f64 > needed && self.can_open_within(rule, group, range)
            })
            .collect();
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        ranked.truncate(MAX_REPLAYED_GROUPS);
        ranked
            .into_iter()
            .map(|(group, _)| group.to_string())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::metric_alerts::engine::{Level, TransitionKind, evaluate};

    const DAY: i64 = MINUTES_PER_DAY;
    // Midnight of some day, in unix minutes.
    const TODAY: i64 = 20_000 * DAY;
    const GROUP: u64 = 42;

    fn rule(condition: &str, extra: serde_json::Value) -> Rule {
        let mut rule = json!({
            "metric": "span_errors",
            "groupBy": "error_group",
            "window": { "minutes": 60 },
            "condition": { "type": condition },
            "warning": 4,
            "checksInARow": 1
        });
        for (key, value) in extra.as_object().unwrap() {
            rule[key] = value.clone();
        }
        Rule::parse(&rule).unwrap()
    }

    fn groups(first_seen: i64, errors: &[(i64, u64)]) -> ErrorGroups {
        let mut groups = ErrorGroups::default();
        groups.add_groups(vec![ErrorGroupRow {
            fingerprint: GROUP,
            first_seen: (first_seen * 60) as u32,
            exception_type: "RateLimitError".to_string(),
            label: "rate_limit".to_string(),
            template: "Rate limit reached".to_string(),
        }]);
        let rows: Vec<ErrorGroupMinute> = errors
            .iter()
            .map(|(minute, errors)| ErrorGroupMinute {
                minute: (minute * 60) as u32,
                fingerprint: GROUP,
                errors: *errors,
            })
            .collect();
        groups.add_minutes(&rows);
        groups
    }

    fn peak(day: i64, peak: u64) -> ErrorGroupDailyPeak {
        ErrorGroupDailyPeak {
            fingerprint: GROUP,
            day,
            peak,
        }
    }

    fn checked(groups: &ErrorGroups, rule: &Rule, minute: i64) -> Vec<String> {
        groups.checked(rule, minute, &HashMap::new())
    }

    #[test]
    fn a_new_group_alerts_once_it_repeats() {
        let rule = rule("new", json!({}));
        let key = group_key(GROUP);
        let first_seen = TODAY + 600;
        let stray = groups(first_seen, &[(first_seen, 1)]);
        assert!(checked(&stray, &rule, first_seen + 10).is_empty());

        let repeating = groups(first_seen, &[(first_seen, 1), (first_seen + 5, 4)]);
        assert_eq!(
            checked(&repeating, &rule, first_seen + 10),
            vec![key.clone()]
        );
        let observation = repeating.observe(&rule, &key, first_seen + 10);
        assert_eq!(observation.value, Some(5.0));
        let mut state = State::default();
        let transition = evaluate(&rule, &mut state, &observation).unwrap();
        assert_eq!(transition.kind, TransitionKind::Opened);
    }

    #[test]
    fn a_muted_group_is_not_a_new_error() {
        let rule = rule("new", json!({}));
        let first_seen = TODAY + 600;
        let mut repeating = groups(first_seen, &[(first_seen, 5)]);
        repeating.set_muted(&[GROUP]);
        assert!(checked(&repeating, &rule, first_seen + 10).is_empty());
    }

    #[test]
    fn a_muted_group_counts_again_above_its_busiest_window() {
        let rule = rule("escalating", json!({}));
        let today = day_of(TODAY);
        let now = TODAY + 600;
        let window = window_of(&rule, now);
        let peaks = [peak(today - 3, 30)];

        let mut usual = groups(TODAY - 20 * DAY, &[(now - 5, 90)]);
        usual.add_peaks(60, &peaks);
        assert_eq!(usual.quiet_errors(&rule, now, window), 90);

        let mut escalating = groups(TODAY - 20 * DAY, &[(now - 5, 91)]);
        escalating.add_peaks(60, &peaks);
        assert_eq!(escalating.quiet_errors(&rule, now, window), 0);

        // Without history a handful is the usual level, a burst is not.
        let quiet = groups(TODAY - 20 * DAY, &[(now - 5, 20)]);
        assert_eq!(quiet.quiet_errors(&rule, now, window), 20);
        let burst = groups(TODAY - 20 * DAY, &[(now - 5, 21)]);
        assert_eq!(burst.quiet_errors(&rule, now, window), 0);
    }

    #[test]
    fn a_group_is_new_until_the_end_of_the_next_day() {
        let rule = rule("new", json!({}));
        let first_seen = TODAY + 600;
        let tomorrow = TODAY + DAY + 900;
        let later = TODAY + 2 * DAY + 30;
        let busy = groups(first_seen, &[(tomorrow - 5, 9), (later - 5, 9)]);
        assert_eq!(checked(&busy, &rule, tomorrow).len(), 1);
        assert!(checked(&busy, &rule, later).is_empty());

        // From then on the group is under `escalating`, and only there.
        let escalating = self::rule("escalating", json!({ "warning": 200 }));
        assert!(checked(&busy, &escalating, tomorrow).is_empty());
        assert_eq!(checked(&busy, &escalating, later).len(), 1);
    }

    #[test]
    fn an_open_incident_stays_checked_after_the_group_stops_being_new() {
        let rule = rule("new", json!({ "resolve": 0 }));
        let key = group_key(GROUP);
        let first_seen = TODAY + 600;
        let later = TODAY + 2 * DAY + 30;
        let busy = groups(first_seen, &[(first_seen, 9), (later - 5, 1)]);

        let mut state = State::default();
        evaluate(
            &rule,
            &mut state,
            &busy.observe(&rule, &key, first_seen + 1),
        );
        let states = HashMap::from([(key.clone(), state.clone())]);
        assert_eq!(busy.checked(&rule, later, &states), vec![key.clone()]);

        // One failed span in the window keeps it open, a silent window resolves it.
        evaluate(&rule, &mut state, &busy.observe(&rule, &key, later));
        assert_eq!(state.level, Level::Warning);
        let silent = busy.observe(&rule, &key, later + 120);
        let transition = evaluate(&rule, &mut state, &silent).unwrap();
        assert_eq!(transition.kind, TransitionKind::Resolved);
    }

    #[test]
    fn escalating_compares_to_the_busiest_window_of_the_week_before() {
        let rule = rule("escalating", json!({ "warning": 200, "minChange": 10 }));
        let key = group_key(GROUP);
        let today = day_of(TODAY);
        let now = TODAY + 600;
        let mut busy = groups(TODAY - 20 * DAY, &[(now - 5, 50)]);
        busy.add_peaks(
            60,
            &[
                // Too old, yesterday and today do not count.
                peak(today - 9, 500),
                peak(today - 8, 20),
                peak(today - 2, 12),
                peak(today - 1, 400),
                peak(today, 400),
            ],
        );

        let observation = busy.observe(&rule, &key, now);
        assert_eq!(observation.baseline, Some(20.0));
        assert_eq!(checked(&busy, &rule, now), vec![key.clone()]);

        // 40 is exactly twice the baseline, which is not above 200%.
        let twice = groups(TODAY - 20 * DAY, &[(now - 5, 40)]);
        let mut twice = twice;
        twice.add_peaks(60, &[peak(today - 3, 20)]);
        assert!(checked(&twice, &rule, now).is_empty());
    }

    #[test]
    fn a_silent_group_coming_back_needs_the_minimum_change() {
        let rule = rule("escalating", json!({ "warning": 200, "minChange": 10 }));
        let now = TODAY + 600;
        let few = groups(TODAY - 20 * DAY, &[(now - 5, 10)]);
        assert_eq!(
            few.observe(&rule, &group_key(GROUP), now).baseline,
            Some(1.0)
        );
        assert!(checked(&few, &rule, now).is_empty());

        let many = groups(TODAY - 20 * DAY, &[(now - 5, 11)]);
        assert_eq!(checked(&many, &rule, now).len(), 1);
    }

    #[test]
    fn checks_the_busiest_groups_that_could_alert() {
        let rule = rule("new", json!({}));
        let now = TODAY + 600;
        let mut many = ErrorGroups::default();
        for fingerprint in 0..(MAX_GROUPS as u64 + 5) {
            many.add_groups(vec![ErrorGroupRow {
                fingerprint,
                first_seen: (TODAY * 60) as u32,
                exception_type: String::new(),
                label: String::new(),
                template: String::new(),
            }]);
            many.add_minutes(&[ErrorGroupMinute {
                minute: ((now - 5) * 60) as u32,
                fingerprint,
                errors: 5 + fingerprint,
            }]);
        }
        let checked = checked(&many, &rule, now);
        assert_eq!(checked.len(), MAX_GROUPS);
        assert_eq!(checked[0], group_key(MAX_GROUPS as u64 + 4));
        assert!(!checked.contains(&group_key(0)));
    }

    #[test]
    fn a_replay_follows_only_groups_of_an_age_the_rule_applies_to() {
        let new = rule("new", json!({}));
        let escalating = rule("escalating", json!({ "warning": 200 }));
        let key = vec![group_key(GROUP)];
        let range = Minutes {
            start: TODAY - 7 * DAY + 600,
            end: TODAY + 600,
        };
        let errors = [(TODAY - 5 * DAY, 50)];

        // Still new on the first day of the replay, and old enough to escalate later in it.
        let young = groups(TODAY - 8 * DAY, &errors);
        assert_eq!(young.candidates(&new, range), key);
        assert_eq!(young.candidates(&escalating, range), key);

        let old = groups(TODAY - 9 * DAY, &errors);
        assert!(old.candidates(&new, range).is_empty());
        assert_eq!(old.candidates(&escalating, range), key);

        // First seen yesterday: new until the replay ends.
        let newest = groups(TODAY - DAY, &[(TODAY - DAY, 50)]);
        assert_eq!(newest.candidates(&new, range), key);
        assert!(newest.candidates(&escalating, range).is_empty());
    }
}
