use meerkat_presentation::language::Locale;
use meerkat_presentation::time::{local_date, relative, reset_time, utc_offset, utc_text};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Asia/Shanghai; local day 20_742 is 2026-10-16.
const OFFSET: i64 = 8 * 3_600;
const TODAY: i64 = 20_742;

fn local(day: i64, hour: i64, minute: i64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs((day * 86_400 + hour * 3_600 + minute * 60 - OFFSET) as u64)
}

fn both(now: SystemTime, updated: SystemTime) -> (String, String) {
    (
        relative(now, updated, OFFSET, Locale::Chinese),
        relative(now, updated, OFFSET, Locale::English),
    )
}

#[test]
fn local_midnight_separates_today_and_yesterday() {
    let now = local(TODAY, 0, 30);
    assert_eq!(
        both(now, local(TODAY, 0, 10)),
        ("20 分钟前".into(), "20m ago".into())
    );
    assert_eq!(
        both(now, local(TODAY - 1, 23, 50)),
        ("昨天".into(), "yesterday".into())
    );
    assert_eq!(
        relative(now, local(TODAY - 1, 23, 50), 0, Locale::English),
        "40m ago",
        "UTC sees the same day"
    );
}

#[test]
fn future_and_recent_times_are_now_and_hours_count_today() {
    let now = local(TODAY, 15, 0);
    assert_eq!(
        both(now, local(TODAY, 16, 0)),
        ("刚刚".into(), "now".into())
    );
    assert_eq!(
        both(now, local(TODAY, 14, 59)),
        ("1 分钟前".into(), "1m ago".into())
    );
    assert_eq!(
        both(now, local(TODAY, 9, 0)),
        ("6 小时前".into(), "6h ago".into())
    );
}

#[test]
fn day_counts_until_30_days_then_dates() {
    let now = local(TODAY, 12, 0);
    assert_eq!(
        both(now, local(TODAY - 7, 12, 0)),
        ("7 天前".into(), "7d ago".into())
    );
    assert_eq!(
        both(now, local(TODAY - 8, 12, 0)),
        ("8 天前".into(), "8d ago".into())
    );
    assert_eq!(
        both(now, local(TODAY - 30, 12, 0)),
        ("30 天前".into(), "30d ago".into())
    );
    assert_eq!(
        both(now, local(TODAY - 31, 12, 0)),
        ("9月15日".into(), "Sep 15".into())
    );
    assert_eq!(
        both(now, local(20_668, 12, 0)),
        ("8月3日".into(), "Aug 3".into())
    );
    assert_eq!(
        both(now, local(20_303, 12, 0)),
        ("2025年8月3日".into(), "Aug 3, 2025".into())
    );
}

#[test]
fn local_offset_is_a_real_time_zone() {
    assert!(utc_offset().abs() <= 14 * 3_600);
}

#[test]
fn local_dates_follow_the_utc_offset() {
    let at = |secs| UNIX_EPOCH + Duration::from_secs(secs);
    assert_eq!(local_date(at(0), 0), "1970-01-01");
    assert_eq!(local_date(at(0), -3600), "1969-12-31");
    assert_eq!(local_date(at(1_792_300_000), 8 * 3600), "2026-10-18");
}

#[test]
fn utc_text_is_claude_codes_stamp_to_the_millisecond() {
    let time = UNIX_EPOCH + Duration::from_millis(1_793_049_690_123);
    assert_eq!(utc_text(time), "2026-10-26T21:21:30.123Z");
    assert_eq!(utc_text(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
}

#[test]
fn a_reset_reads_as_a_time_today_then_tomorrow_a_weekday_and_a_date() {
    // TODAY, 2026-10-16, is a Friday.
    let now = local(TODAY, 10, 0);
    let both = |at| {
        (
            reset_time(now, at, OFFSET, Locale::Chinese),
            reset_time(now, at, OFFSET, Locale::English),
        )
    };
    assert_eq!(both(local(TODAY, 14, 5)), ("14:05".into(), "14:05".into()));
    assert_eq!(
        both(local(TODAY + 1, 0, 30)),
        ("明天 00:30".into(), "tomorrow 00:30".into())
    );
    assert_eq!(
        both(local(TODAY + 6, 21, 0)),
        ("周四 21:00".into(), "Thu 21:00".into())
    );
    assert_eq!(
        both(local(TODAY + 7, 9, 0)),
        ("10月23日 09:00".into(), "Oct 23 09:00".into())
    );
    assert_eq!(both(local(TODAY, 9, 59)).0, "09:59", "already past");
}
