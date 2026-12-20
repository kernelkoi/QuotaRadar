//! 本地时间格式化。界面由前端按浏览器本地时区渲染，后端生成的事件详情与日志时间戳用同一口径，
//! 避免详情里出现 UTC 而界面其余部分是本地时间。
//! `time` 只启用了 local-offset 特性、不带格式化器，因此手工拼接字段。

use time::{OffsetDateTime, UtcOffset};

/// Unix 秒 → 本地日期 `YYYY-MM-DD`。
pub fn fmt_local_date(ts: i64) -> String {
    let dt = OffsetDateTime::from_unix_timestamp(ts).unwrap_or(OffsetDateTime::UNIX_EPOCH);
    let (dt, _) = match UtcOffset::current_local_offset() {
        Ok(offset) => (dt.to_offset(offset), ""),
        Err(_) => (dt, " UTC"),
    };
    format!("{:04}-{:02}-{:02}", dt.year(), u8::from(dt.month()), dt.day())
}

/// Unix 秒 → 本地时间 `YYYY-MM-DD HH:MM`；无法确定本地时区时退回 UTC 并加 ` UTC` 后缀。
pub fn fmt_local_minute(ts: i64) -> String {
    let dt = OffsetDateTime::from_unix_timestamp(ts).unwrap_or(OffsetDateTime::UNIX_EPOCH);
    fmt(dt, false)
}

/// 当前本地时间 `YYYY-MM-DD HH:MM:SS`，用于日志。
pub fn now_local_second() -> String {
    fmt(OffsetDateTime::now_utc(), true)
}

fn fmt(utc: OffsetDateTime, with_seconds: bool) -> String {
    let (dt, suffix) = match UtcOffset::current_local_offset() {
        Ok(offset) => (utc.to_offset(offset), ""),
        Err(_) => (utc, " UTC"),
    };
    let mut s = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        dt.year(),
        u8::from(dt.month()),
        dt.day(),
        dt.hour(),
        dt.minute()
    );
    if with_seconds {
        s.push_str(&format!(":{:02}", dt.second()));
    }
    s.push_str(suffix);
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 本地偏移已知时不得带 UTC 后缀，且与 time crate 的本地换算一致
    #[test]
    fn local_offset_known_matches_time_conversion() {
        if let Ok(offset) = UtcOffset::current_local_offset() {
            let local = OffsetDateTime::from_unix_timestamp(0).unwrap().to_offset(offset);
            let expected = format!(
                "{:04}-{:02}-{:02} {:02}:{:02}",
                local.year(),
                u8::from(local.month()),
                local.day(),
                local.hour(),
                local.minute()
            );
            assert_eq!(fmt_local_minute(0), expected);
            assert_eq!(now_local_second().len(), 19);
        }
    }

    /// 本地偏移不可知（非 Windows 的多线程进程）时必须明确标注 UTC，不能冒充本地时间
    #[test]
    fn unknown_offset_is_labelled() {
        if UtcOffset::current_local_offset().is_err() {
            assert!(fmt_local_minute(0).ends_with(" UTC"));
            assert!(now_local_second().ends_with(" UTC"));
        }
    }

    #[test]
    fn invalid_timestamp_does_not_panic() {
        assert_eq!(fmt_local_minute(i64::MAX).len(), fmt_local_minute(0).len());
    }
}
