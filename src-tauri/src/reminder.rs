//! When to rescan in the background, when to remind, and what the tray
//! says: pure rules, tested without a clock, a tray or a toast. Nothing
//! here can clean or delete; `schedule.rs` applies these rules.

use serde::{Deserialize, Serialize};

use crate::model::Candidate;

#[cfg_attr(not(test), allow(dead_code))] // step 3: used from Task 8
pub const HOUR: i64 = 3_600;
#[cfg_attr(not(test), allow(dead_code))] // step 3: used from Task 8
pub const DAY: i64 = 24 * HOUR;
#[cfg_attr(not(test), allow(dead_code))] // step 3: used from Task 8
pub const WEEK: i64 = 7 * DAY;
#[cfg_attr(not(test), allow(dead_code))] // step 3: used from Task 8
/// Sizes in reminders are GiB, as the UI's `humanSize` shows them.
pub const GIB: u64 = 1 << 30;
#[cfg_attr(not(test), allow(dead_code))] // step 3: used from Task 8
/// A reminder repeats once the total has grown by this much (spec: 5 GB).
pub const GROWTH: u64 = 5 * GIB;
#[allow(dead_code)] // step 3: used from Task 8
/// The first check after start: a sign-in is busy (Decision 4).
pub const FIRST_CHECK_SECS: i64 = 2 * 60;
#[cfg_attr(not(test), allow(dead_code))] // step 3: used from Task 8
/// How often the scheduler checks when nothing is due sooner.
pub const CHECK_SECS: i64 = HOUR;
#[cfg_attr(not(test), allow(dead_code))] // step 3: used from Task 8
/// How soon a due scan that had to wait is tried again.
pub const RETRY_SECS: i64 = 10 * 60;
#[cfg_attr(not(test), allow(dead_code))] // step 3: used from Task 8
/// `paused_until` for "until I resume".
pub const UNTIL_RESUMED: i64 = i64::MAX;

#[cfg_attr(not(test), allow(dead_code))] // step 3: used from Task 6
/// `%APPDATA%\Sweep\schedule.json`. Kept apart from `settings.json`, which
/// the Settings panel saves whole (Decision 2).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ScheduleState {
    /// When the last scan that ran to the end finished, whoever started it.
    pub last_scan_at: Option<i64>,
    /// The total the last reminder showed, and when it showed.
    pub notified_total: Option<u64>,
    pub notified_at: Option<i64>,
    /// No reminders until then (`UNTIL_RESUMED`: until the user resumes).
    pub paused_until: Option<i64>,
    /// The pre-ticked total last counted (after a scan or clean): the
    /// tooltip at start, without loading the results (Decision 17).
    pub last_total: Option<u64>,
}

impl ScheduleState {
    #[cfg_attr(not(test), allow(dead_code))] // step 3: used from Task 8
    pub fn paused(&self, now: i64) -> bool {
        self.paused_until.is_some_and(|until| now < until)
    }
}

#[cfg_attr(not(test), allow(dead_code))] // step 3: used from Task 8
/// What the scheduler does next.
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Scan,
    /// Check again after this many seconds.
    Wait(i64),
}

#[cfg_attr(not(test), allow(dead_code))] // step 3: used from Task 8
/// Is a daily scan due, and may it run now? `window_open`: the user is
/// looking at the results (Decision 5). `busy`: a scan or clean is running,
/// or Sweep is quitting.
pub fn next_step(now: i64, last_scan_at: Option<i64>, window_open: bool, busy: bool) -> Step {
    if let Some(at) = last_scan_at {
        let age = now - at;
        // Up to a day in the future (clock moved back) counts as fresh.
        if age > -DAY && age < DAY {
            return Step::Wait((DAY - age).min(CHECK_SECS));
        }
    }
    if window_open || busy {
        Step::Wait(RETRY_SECS)
    } else {
        Step::Scan
    }
}

#[cfg_attr(not(test), allow(dead_code))] // step 3: used from Task 6
/// What reminders and the tray count: eligible, pre-ticked rows.
pub fn pre_ticked_total(cands: &[Candidate]) -> u64 {
    cands
        .iter()
        .filter(|c| c.eligible && c.pre_ticked)
        .filter_map(|c| c.size)
        .fold(0u64, u64::saturating_add)
}

#[cfg_attr(not(test), allow(dead_code))] // step 3: used from Task 8
/// The reminder threshold in bytes (at least 1 GiB).
pub fn threshold_bytes(gb: u32) -> u64 {
    u64::from(gb.max(1)) * GIB
}

#[cfg_attr(not(test), allow(dead_code))] // step 3: used from Task 8
/// Should `total` raise a reminder now? `Some(state to save)` if so (the
/// reminder is recorded only when shown), `None` if not.
pub fn remind(s: &ScheduleState, total: u64, threshold: u64, now: i64) -> Option<ScheduleState> {
    if total < threshold || s.paused(now) {
        return None;
    }
    let again = match (s.notified_total, s.notified_at) {
        (Some(last), Some(at)) => total >= last.saturating_add(GROWTH) || now - at >= WEEK || now < at,
        _ => true,
    };
    again.then(|| ScheduleState { notified_total: Some(total), notified_at: Some(now), ..s.clone() })
}

#[cfg_attr(not(test), allow(dead_code))] // step 3: used from Task 8
/// Same text as the UI's `humanSize`: "1.5 KB", "34.0 GB", "150 GB".
pub fn human_size(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    let mut v = bytes as f64 / 1024.0;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if v >= 100.0 {
        format!("{v:.0} {}", UNITS[i])
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

#[cfg_attr(not(test), allow(dead_code))] // step 3: used from Task 8
/// The tray tooltip: the latest total, or just the name with no results.
pub fn tooltip(total: Option<u64>) -> String {
    match total {
        Some(t) => toast_title(t),
        None => "Sweep".into(),
    }
}

#[cfg_attr(not(test), allow(dead_code))] // step 3: used from Task 8
pub fn toast_title(total: u64) -> String {
    format!("Sweep: {} reclaimable", human_size(total))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::GitBadge;
    use crate::model::CandidateKind;

    const NOW: i64 = 1_800_000_000;

    fn row(size: Option<u64>, eligible: bool, pre_ticked: bool) -> Candidate {
        Candidate {
            id: format!("{size:?}-{eligible}-{pre_ticked}"),
            kind: CandidateKind::ProjectFolder,
            path: r"C:\p\node_modules".into(),
            folder: "node_modules".into(),
            project: r"C:\p".into(),
            size,
            badge: GitBadge::Clean,
            last_touched: None,
            eligible,
            reason: None,
            note: None,
            pre_ticked,
            tick_reason: None,
            canonical: String::new(),
        }
    }

    #[test]
    fn the_total_counts_eligible_pre_ticked_sized_rows_only() {
        let rows = [
            row(Some(10), true, true),
            row(Some(20), true, false),
            row(Some(40), false, true),
            row(None, true, true),
        ];
        assert_eq!(pre_ticked_total(&rows), 10);
        assert_eq!(pre_ticked_total(&[]), 0);
        assert_eq!(pre_ticked_total(&[row(Some(u64::MAX), true, true), row(Some(5), true, true)]), u64::MAX);
    }

    #[test]
    fn a_scan_is_due_after_a_day_or_when_never_run() {
        assert_eq!(next_step(NOW, None, false, false), Step::Scan);
        assert_eq!(next_step(NOW, Some(NOW - DAY), false, false), Step::Scan);
        assert_eq!(next_step(NOW, Some(NOW - 2 * DAY), false, false), Step::Scan);
        assert_eq!(next_step(NOW, Some(NOW - HOUR), false, false), Step::Wait(CHECK_SECS));
        // Due sooner than an hour: wake when it is due.
        assert_eq!(next_step(NOW, Some(NOW - DAY + 1800), false, false), Step::Wait(1800));
    }

    #[test]
    fn a_due_scan_waits_while_the_window_is_open_or_sweep_is_busy() {
        assert_eq!(next_step(NOW, None, true, false), Step::Wait(RETRY_SECS));
        assert_eq!(next_step(NOW, None, false, true), Step::Wait(RETRY_SECS));
        assert_eq!(next_step(NOW, Some(NOW - 3 * DAY), true, true), Step::Wait(RETRY_SECS));
        // Not due: the window doesn't matter.
        assert_eq!(next_step(NOW, Some(NOW - HOUR), true, true), Step::Wait(CHECK_SECS));
    }

    #[test]
    fn a_last_scan_in_the_future_counts_as_fresh_for_a_day_only() {
        assert_eq!(next_step(NOW, Some(NOW + 600), false, false), Step::Wait(CHECK_SECS));
        assert_eq!(next_step(NOW, Some(NOW + 2 * DAY), false, false), Step::Scan);
    }

    fn notified(total: u64, at: i64) -> ScheduleState {
        ScheduleState { notified_total: Some(total), notified_at: Some(at), ..ScheduleState::default() }
    }

    #[test]
    fn the_first_reminder_needs_the_threshold() {
        let t = threshold_bytes(20);
        let s = ScheduleState::default();
        assert_eq!(remind(&s, t - 1, t, NOW), None);
        let next = remind(&s, t, t, NOW).expect("at the threshold");
        assert_eq!((next.notified_total, next.notified_at), (Some(t), Some(NOW)));
    }

    #[test]
    fn a_reminder_repeats_after_5_gb_more_or_7_days() {
        let t = threshold_bytes(20);
        let s = notified(30 * GIB, NOW);
        assert_eq!(remind(&s, 30 * GIB, t, NOW + DAY), None, "same total next day");
        assert_eq!(remind(&s, 35 * GIB - 1, t, NOW + DAY), None, "grown by less than 5 GB");
        assert!(remind(&s, 35 * GIB, t, NOW + DAY).is_some(), "grown by 5 GB");
        assert_eq!(remind(&s, 30 * GIB, t, NOW + WEEK - 1), None);
        assert!(remind(&s, 30 * GIB, t, NOW + WEEK).is_some(), "a week later");
        // Below the threshold, no reminder whatever the record says.
        assert_eq!(remind(&s, t - 1, t, NOW + 2 * WEEK), None);
    }

    #[test]
    fn a_reminder_recorded_in_the_future_does_not_block_new_ones() {
        let t = threshold_bytes(20);
        assert!(remind(&notified(30 * GIB, NOW + DAY), 30 * GIB, t, NOW).is_some());
    }

    #[test]
    fn paused_reminders_stay_quiet_until_the_pause_ends() {
        let t = threshold_bytes(1);
        let day = ScheduleState { paused_until: Some(NOW + DAY), ..ScheduleState::default() };
        assert_eq!(remind(&day, 50 * GIB, t, NOW), None);
        assert!(remind(&day, 50 * GIB, t, NOW + DAY).is_some(), "the pause has ended");
        let forever = ScheduleState { paused_until: Some(UNTIL_RESUMED), ..ScheduleState::default() };
        assert_eq!(remind(&forever, 50 * GIB, t, NOW + 10 * 365 * DAY), None);
        assert!(forever.paused(NOW) && !ScheduleState::default().paused(NOW));
    }

    #[test]
    fn a_shown_reminder_keeps_the_rest_of_the_state() {
        let s = ScheduleState { last_scan_at: Some(7), paused_until: Some(NOW - 1), ..ScheduleState::default() };
        let next = remind(&s, 25 * GIB, threshold_bytes(20), NOW).unwrap();
        assert_eq!((next.last_scan_at, next.paused_until), (Some(7), Some(NOW - 1)));
    }

    #[test]
    fn threshold_is_in_gib_and_at_least_one() {
        assert_eq!(threshold_bytes(0), GIB);
        assert_eq!(threshold_bytes(20), 20 * GIB);
    }

    #[test]
    fn sizes_read_like_the_ui() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(1023), "1023 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(34 * GIB), "34.0 GB");
        assert_eq!(human_size(150 * GIB), "150 GB");
        assert_eq!(human_size(3 * 1024 * GIB), "3.0 TB");
    }

    #[test]
    fn tooltip_and_toast_texts() {
        assert_eq!(tooltip(None), "Sweep");
        assert_eq!(tooltip(Some(34 * GIB)), "Sweep: 34.0 GB reclaimable");
        assert_eq!(toast_title(34 * GIB), "Sweep: 34.0 GB reclaimable");
    }

    #[test]
    fn schedule_state_is_camel_case_and_tolerates_missing_fields() {
        let s = ScheduleState { last_scan_at: Some(1), ..ScheduleState::default() };
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains(r#""lastScanAt":1"#), "{json}");
        let back: ScheduleState = serde_json::from_str("{}").unwrap();
        assert_eq!(back, ScheduleState::default());
    }
}
