//! 时间的人话格式（历史面板用）：相对时间 + 当天时刻 + 跨天日期。
//!
//! 不引入 chrono：日期差用 Howard Hinnant 的 civil-from-days（二十行纯函数），
//! 本地时区借 `localtime_r`（macOS libc，线程安全的 `_r` 变体）。

use std::time::{SystemTime, UNIX_EPOCH};

unsafe extern "C" {
    #[cfg(windows)]
    fn _localtime64_s(result: *mut Tm, timep: *const i64) -> i32;
    #[cfg(unix)]
    fn localtime_r(timep: *const i64, result: *mut Tm) -> *mut Tm;
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Tm {
    tm_sec: i32,
    tm_min: i32,
    tm_hour: i32,
    tm_mday: i32,
    tm_mon: i32,
    tm_year: i32,
    tm_wday: i32,
    tm_yday: i32,
    tm_isdst: i32,
    tm_gmtoff: i64,
    tm_zone: *const std::os::raw::c_char,
}

/// 本地时间的 (年, 月, 日, 时, 分)。
fn civil_local(epoch_secs: i64) -> (i32, i32, i32, i32, i32) {
    // SAFETY: localtime_r 只写调用方提供的结构体，线程安全（_r 后缀）。
    unsafe {
        let mut tm = Tm::default();
        let t = epoch_secs;
        #[cfg(unix)]
        let failed = localtime_r(&t, &mut tm).is_null();
        #[cfg(windows)]
        let failed = t < 0 || _localtime64_s(&mut tm, &t) != 0;
        if failed {
            return (1970, 1, 1, 0, 0);
        }
        (
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
        )
    }
}

fn civil_utc_days_from_civil(y: i32, m: i32, d: i32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y } as i64;
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = ((m + 9) % 12) as i64;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// 本地钟点 `HH:MM`。静默截止时间用它，不带日期。
pub fn format_clock(epoch_secs: f64) -> String {
    let (_, _, _, hour, minute) = civil_local(epoch_secs.floor() as i64);
    format!("{hour:02}:{minute:02}")
}

/// 有截止时间就写钟点，否则只说还在静默。
pub fn silence_label(until_epoch: Option<f64>) -> String {
    match until_epoch {
        Some(until) => format!("静默至 {}", format_clock(until)),
        None => "静默中".into(),
    }
}

pub fn now_epoch() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// 此刻的本地钟点（分钟数，0…1439）。定时静默按它判定。
pub fn local_minute_of_day() -> u32 {
    let (_, _, _, hour, minute) = civil_local(now_epoch());
    (hour.clamp(0, 23) as u32) * 60 + (minute.clamp(0, 59) as u32)
}

pub fn history_day(epoch_secs: f64, now: i64) -> &'static str {
    let (y, m, d, _, _) = civil_local(epoch_secs.floor() as i64);
    let (ny, nm, nd, _, _) = civil_local(now);
    match civil_utc_days_from_civil(ny, nm, nd) - civil_utc_days_from_civil(y, m, d) {
        0 => "今天",
        1 => "昨天",
        2.. => "更早",
        _ => "未来",
    }
}

/// 历史面板的时间戳：
/// - 刚刚 / N 分钟前（一小时内）
/// - 今天 HH:MM
/// - 昨天 HH:MM
/// - 今年 MM-DD HH:MM
/// - 更早 YYYY-MM-DD
pub fn format_timestamp(epoch_secs: f64, now: i64) -> String {
    let secs = epoch_secs.floor() as i64;
    let delta = now.saturating_sub(secs);
    if delta < 60 {
        return "刚刚".into();
    }
    if delta < 3600 {
        return format!("{} 分钟前", delta / 60);
    }
    let (y, mo, d, h, mi) = civil_local(secs);
    let (ny, nmo, nd, _, _) = civil_local(now);
    let day = civil_utc_days_from_civil(y, mo, d);
    let today = civil_utc_days_from_civil(ny, nmo, nd);
    match today - day {
        0 => format!("{h:02}:{mi:02}"),
        1 => format!("昨天 {h:02}:{mi:02}"),
        _ if y == ny => format!("{mo:02}-{d:02} {h:02}:{mi:02}"),
        _ => format!("{y:04}-{mo:02}-{d:02}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_within_an_hour() {
        let now = 1_700_000_000;
        assert_eq!(format_timestamp(now as f64, now), "刚刚");
        assert_eq!(format_timestamp((now - 59) as f64, now), "刚刚");
        assert_eq!(format_timestamp((now - 60) as f64, now), "1 分钟前");
        assert_eq!(format_timestamp((now - 3599) as f64, now), "59 分钟前");
    }

    #[test]
    fn older_entries_show_wall_clock() {
        let now = 1_700_000_000;
        let two_hours_ago = format_timestamp((now - 7200) as f64, now);
        assert!(
            two_hours_ago.contains(':') || two_hours_ago.starts_with("昨天"),
            "{two_hours_ago}"
        );
        let last_year = format_timestamp((now - 400 * 86_400) as f64, now);
        assert!(last_year.starts_with("20"), "{last_year}");
    }

    #[test]
    fn clock_matches_local_civil_time() {
        let now = 1_700_000_000;
        let (_, _, _, hour, minute) = civil_local(now);
        assert_eq!(format_clock(now as f64), format!("{hour:02}:{minute:02}"));
        assert_eq!(silence_label(None), "静默中");
        assert_eq!(
            silence_label(Some(now as f64)),
            format!("静默至 {hour:02}:{minute:02}")
        );
    }

    #[test]
    fn civil_days_round_trip() {
        assert_eq!(civil_utc_days_from_civil(1970, 1, 1), 0);
        assert_eq!(civil_utc_days_from_civil(2024, 2, 29), 19782);
    }
}
