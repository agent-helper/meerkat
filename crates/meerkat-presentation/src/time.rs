//! Times as Meerkat shows and stamps them: relative ages, local dates and the UTC text
//! Claude Code writes in its records. Pure, but for reading the local UTC offset.
use crate::language::Locale;
use std::time::SystemTime;

const DAY: i64 = 86_400;

fn seconds(time: SystemTime) -> i64 {
    match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(duration) => duration.as_secs() as i64,
        Err(error) => -(error.duration().as_secs() as i64),
    }
}

fn local_day(time: SystemTime, utc_offset: i64) -> i64 {
    (seconds(time) + utc_offset).div_euclid(DAY)
}

/// Days since 1970-01-01 to (year, month, day); Howard Hinnant's civil_from_days.
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(month <= 2), month, day)
}

/// `time` as `YYYY-MM-DDTHH:MM:SS.mmmZ`, the form Claude Code stamps its records in.
pub fn utc_text(time: SystemTime) -> String {
    let millis = match time.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(duration) => duration.as_millis() as i64,
        Err(error) => -(error.duration().as_millis() as i64),
    };
    let secs = millis.div_euclid(1_000);
    let (year, month, day) = civil(secs.div_euclid(DAY));
    let rest = secs.rem_euclid(DAY);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rest / 3_600,
        rest % 3_600 / 60,
        rest % 60,
        millis.rem_euclid(1_000)
    )
}

/// The local day of `time` as `YYYY-MM-DD`.
pub fn local_date(time: SystemTime, utc_offset: i64) -> String {
    let (year, month, day) = civil(local_day(time, utc_offset));
    format!("{year:04}-{month:02}-{day:02}")
}

pub fn relative(now: SystemTime, updated: SystemTime, utc_offset: i64, locale: Locale) -> String {
    let chinese = locale == Locale::Chinese;
    let days = local_day(now, utc_offset) - local_day(updated, utc_offset);
    let elapsed = seconds(now) - seconds(updated);
    match days {
        ..=0 if elapsed < 60 => if chinese { "刚刚" } else { "now" }.into(),
        ..=0 if elapsed < 3_600 => {
            let minutes = elapsed / 60;
            if chinese {
                format!("{minutes} 分钟前")
            } else {
                format!("{minutes}m ago")
            }
        }
        ..=0 => {
            let hours = elapsed / 3_600;
            if chinese {
                format!("{hours} 小时前")
            } else {
                format!("{hours}h ago")
            }
        }
        1 => if chinese { "昨天" } else { "yesterday" }.into(),
        2..=30 => {
            if chinese {
                format!("{days} 天前")
            } else {
                format!("{days}d ago")
            }
        }
        _ => {
            const MONTHS: [&str; 12] = [
                "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
            ];
            let (year, month, day) = civil(local_day(updated, utc_offset));
            let same_year = civil(local_day(now, utc_offset)).0 == year;
            let name = MONTHS[month as usize - 1];
            match (chinese, same_year) {
                (true, true) => format!("{month}月{day}日"),
                (true, false) => format!("{year}年{month}月{day}日"),
                (false, true) => format!("{name} {day}"),
                (false, false) => format!("{name} {day}, {year}"),
            }
        }
    }
}

/// When a limit starts over, `at`, seen at `now`: the local time today, `明天`/`tomorrow`
/// with it, the weekday within a week, else the date (`周四 21:00`, `Thu 21:00`,
/// `11月20日 09:00`, `Nov 20 09:00`).
pub fn reset_time(now: SystemTime, at: SystemTime, utc_offset: i64, locale: Locale) -> String {
    let chinese = locale == Locale::Chinese;
    let day = local_day(at, utc_offset);
    let rest = (seconds(at) + utc_offset).rem_euclid(DAY);
    let clock = format!("{:02}:{:02}", rest / 3_600, rest % 3_600 / 60);
    match day - local_day(now, utc_offset) {
        ..=0 => clock,
        1 if chinese => format!("明天 {clock}"),
        1 => format!("tomorrow {clock}"),
        2..=6 => {
            // 1970-01-01 was a Thursday.
            let weekday = (day + 4).rem_euclid(7) as usize;
            let name = if chinese {
                ["周日", "周一", "周二", "周三", "周四", "周五", "周六"][weekday]
            } else {
                ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][weekday]
            };
            format!("{name} {clock}")
        }
        _ => {
            const MONTHS: [&str; 12] = [
                "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
            ];
            let (_, month, date) = civil(day);
            if chinese {
                format!("{month}月{date}日 {clock}")
            } else {
                format!("{} {date} {clock}", MONTHS[month as usize - 1])
            }
        }
    }
}

/// Seconds east of UTC right now; 0 when unknown. DST changes for older dates are ignored.
pub fn utc_offset() -> i64 {
    #[cfg(unix)]
    {
        // SAFETY: localtime_r only writes into the provided `tm`.
        unsafe {
            let now = libc::time(std::ptr::null_mut());
            let mut tm = std::mem::zeroed::<libc::tm>();
            if libc::localtime_r(&now, &mut tm).is_null() {
                0
            } else {
                tm.tm_gmtoff as i64
            }
        }
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
        let mut info = TIME_ZONE_INFORMATION::default();
        // SAFETY: the API only fills the provided struct.
        let bias = match unsafe { GetTimeZoneInformation(&mut info) } {
            1 => info.Bias + info.StandardBias, // TIME_ZONE_ID_STANDARD
            2 => info.Bias + info.DaylightBias, // TIME_ZONE_ID_DAYLIGHT
            u32::MAX => return 0,               // TIME_ZONE_ID_INVALID
            _ => info.Bias,
        };
        -i64::from(bias) * 60
    }
    #[cfg(not(any(unix, windows)))]
    {
        0
    }
}
