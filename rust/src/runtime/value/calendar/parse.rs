//! 固定日期/时间拼写、毫秒精度和四位 UTC 年份是既有边界合同。

use super::Error;
use chrono::{Datelike, Timelike};

pub(super) fn datetime(value: i64) -> Result<chrono::DateTime<chrono::Utc>, Error> {
    chrono::DateTime::from_timestamp_millis(value)
        .filter(|value| (0..=9999).contains(&value.year()))
        .ok_or("DateTime is outside the four-digit UTC calendar range")
}

pub(super) fn datetime_text(text: &str) -> Result<i64, Error> {
    if let Some(fraction) = text.get(19..).and_then(|tail| tail.strip_prefix('.'))
        && fraction.bytes().take_while(u8::is_ascii_digit).count() > 3
    {
        return Err("DateTime requires at most three fractional digits");
    }
    let parsed =
        chrono::DateTime::parse_from_rfc3339(text).map_err(|_| "invalid RFC3339 DateTime")?;
    if parsed.nanosecond() >= 1_000_000_000 || parsed.nanosecond() % 1_000_000 != 0 {
        return Err("DateTime requires millisecond precision and no leap seconds");
    }
    let value = parsed.timestamp_millis();
    datetime(value)?;
    Ok(value)
}

pub(super) fn date_text(text: &str) -> Result<i64, Error> {
    if text.len() != 10
        || text.as_bytes()[4] != b'-'
        || text.as_bytes()[7] != b'-'
        || !text
            .bytes()
            .enumerate()
            .all(|(index, byte)| matches!(index, 4 | 7) || byte.is_ascii_digit())
    {
        return Err("Date must use YYYY-MM-DD");
    }
    let date =
        chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").map_err(|_| "invalid calendar Date")?;
    Ok(date
        .and_hms_opt(0, 0, 0)
        .expect("midnight")
        .and_utc()
        .timestamp_millis())
}

pub(super) fn time_text(text: &str) -> Result<i64, Error> {
    let bytes = text.as_bytes();
    if !matches!(bytes.len(), 8 | 12)
        || bytes[2] != b':'
        || bytes[5] != b':'
        || (bytes.len() == 12 && bytes[8] != b'.')
        || !bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| matches!(index, 2 | 5 | 8) || byte.is_ascii_digit())
    {
        return Err("Time must use HH:MM:SS[.sss]");
    }
    let time =
        chrono::NaiveTime::parse_from_str(text, "%H:%M:%S%.f").map_err(|_| "invalid clock Time")?;
    if time.nanosecond() >= 1_000_000_000 {
        return Err("Time does not accept leap seconds");
    }
    Ok(i64::from(time.num_seconds_from_midnight()) * 1000
        + i64::from(time.nanosecond() / 1_000_000))
}
