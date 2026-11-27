//! 日历值保留 i64 毫秒表示，解析和格式化复用 Chrono 的 UTC 日历校验。
//! 日期时间运算只检查 i64 溢出；超出四位年份的结果仍是值，在格式化时失败。

mod parse;
#[cfg(feature = "testing")]
pub mod testing;
#[cfg(feature = "wire")]
mod wire;

type Error = &'static str;
use chrono::Timelike;
use std::{fmt, fmt::Write, str::FromStr};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct DateTime(i64);
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date(i64);
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Time(i64);
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Duration(i64);

/// 单调时间相对进程内首次读取；业务测试时钟不能改变实际耗时与资源期限。
pub fn monotonic_nanos() -> Result<i64, Error> {
    static ORIGIN: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    i64::try_from(
        ORIGIN
            .get_or_init(std::time::Instant::now)
            .elapsed()
            .as_nanos(),
    )
    .map_err(|_| "monotonic time is out of Int range")
}

impl DateTime {
    pub const fn from_millis(value: i64) -> Self {
        Self(value)
    }
    pub const fn millis(self) -> i64 {
        self.0
    }
    /// 系统时钟属于外部边界；毫秒转换越界明确失败，不制造替代时间。
    pub fn now() -> Result<Self, Error> {
        #[cfg(feature = "testing")]
        if let Some(value) = testing::now() {
            return Ok(Self(value));
        }
        Self::system_now()
    }

    fn system_now() -> Result<Self, Error> {
        use std::time::{SystemTime, UNIX_EPOCH};
        let millis = match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(value) => value.as_millis() as i128,
            Err(error) => -(error.duration().as_millis() as i128),
        };
        i64::try_from(millis)
            .map(Self)
            .map_err(|_| "system time is out of range")
    }

    pub fn parse(text: &str) -> Result<Self, Error> {
        parse::datetime_text(text).map(Self)
    }

    pub fn display(self) -> Result<impl fmt::Display, Error> {
        let value = parse::datetime(self.0)?;
        let format = if value.timestamp_subsec_millis() == 0 {
            "%Y-%m-%dT%H:%M:%SZ"
        } else {
            "%Y-%m-%dT%H:%M:%S%.3fZ"
        };
        Ok(value.naive_utc().format(format))
    }

    pub fn format(self) -> Result<String, Error> {
        Ok(render(self.display()?, 24))
    }

    pub fn checked_add(self, duration: Duration) -> Result<Self, Error> {
        self.0
            .checked_add(duration.0)
            .map(Self)
            .ok_or("DateTime addition overflow")
    }

    pub fn checked_sub(self, duration: Duration) -> Result<Self, Error> {
        self.0
            .checked_sub(duration.0)
            .map(Self)
            .ok_or("DateTime subtraction overflow")
    }

    pub fn difference(self, earlier: Self) -> Result<Duration, Error> {
        self.0
            .checked_sub(earlier.0)
            .map(Duration)
            .ok_or("Duration difference overflow")
    }
}

impl Date {
    pub fn parse(text: &str) -> Result<Self, Error> {
        parse::date_text(text).map(Self)
    }

    pub fn display(self) -> impl fmt::Display {
        // Date 只能由已校验的解析构造，内部不再次检查年份与午夜。
        chrono::DateTime::from_timestamp_millis(self.0)
            .expect("validated date")
            .date_naive()
            .format("%Y-%m-%d")
    }

    pub fn format(self) -> String {
        render(self.display(), 10)
    }
}

impl Time {
    pub fn parse(text: &str) -> Result<Self, Error> {
        parse::time_text(text).map(Self)
    }

    pub fn display(self) -> impl fmt::Display {
        // 解析已保证一天内的毫秒值，格式化直接交给 Chrono。
        let time = chrono::NaiveTime::from_num_seconds_from_midnight_opt(
            (self.0 / 1000) as u32,
            (self.0 % 1000) as u32 * 1_000_000,
        )
        .expect("validated time of day");
        time.format(if time.nanosecond() == 0 {
            "%H:%M:%S"
        } else {
            "%H:%M:%S%.3f"
        })
    }

    pub fn format(self) -> String {
        render(self.display(), 12)
    }
}

impl Duration {
    pub const fn from_millis(value: i64) -> Self {
        Self(value)
    }
    pub const fn millis(self) -> i64 {
        self.0
    }
}

fn render(value: impl fmt::Display, capacity: usize) -> String {
    let mut text = String::with_capacity(capacity);
    write!(text, "{value}").expect("validated calendar format");
    text
}

impl FromStr for DateTime {
    type Err = Error;
    fn from_str(value: &str) -> Result<Self, Error> {
        Self::parse(value)
    }
}
impl FromStr for Date {
    type Err = Error;
    fn from_str(value: &str) -> Result<Self, Error> {
        Self::parse(value)
    }
}
impl FromStr for Time {
    type Err = Error;
    fn from_str(value: &str) -> Result<Self, Error> {
        Self::parse(value)
    }
}
