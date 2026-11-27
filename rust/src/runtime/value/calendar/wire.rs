//! 协议入口借用文本解析；输出直接写入 serializer，不构造中间 String。
use super::{Date, DateTime, Duration, Time};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

impl Serialize for DateTime {
    fn serialize<S: Serializer>(&self, encoder: S) -> Result<S::Ok, S::Error> {
        encoder.collect_str(&self.display().map_err(serde::ser::Error::custom)?)
    }
}
impl Serialize for Date {
    fn serialize<S: Serializer>(&self, encoder: S) -> Result<S::Ok, S::Error> {
        encoder.collect_str(&self.display())
    }
}
impl Serialize for Time {
    fn serialize<S: Serializer>(&self, encoder: S) -> Result<S::Ok, S::Error> {
        encoder.collect_str(&self.display())
    }
}
impl Serialize for Duration {
    fn serialize<S: Serializer>(&self, encoder: S) -> Result<S::Ok, S::Error> {
        encoder.serialize_i64(self.millis())
    }
}

fn text<'de, T: std::str::FromStr, D: Deserializer<'de>>(decoder: D) -> Result<T, D::Error>
where
    T::Err: std::fmt::Display,
{
    struct CalendarText<T>(std::marker::PhantomData<T>);
    impl<'de, T: std::str::FromStr> serde::de::Visitor<'de> for CalendarText<T>
    where
        T::Err: std::fmt::Display,
    {
        type Value = T;
        fn expecting(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            output.write_str("a calendar string")
        }
        fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<T, E> {
            value.parse().map_err(E::custom)
        }
    }
    decoder.deserialize_str(CalendarText(std::marker::PhantomData))
}

impl<'de> Deserialize<'de> for DateTime {
    fn deserialize<D: Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        text(decoder)
    }
}
impl<'de> Deserialize<'de> for Date {
    fn deserialize<D: Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        text(decoder)
    }
}
impl<'de> Deserialize<'de> for Time {
    fn deserialize<D: Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        text(decoder)
    }
}
impl<'de> Deserialize<'de> for Duration {
    fn deserialize<D: Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        i64::deserialize(decoder).map(Self::from_millis)
    }
}
