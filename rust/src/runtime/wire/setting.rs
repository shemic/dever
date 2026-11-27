//! 配置只在启动入口解码；Value 区分“字段缺失”和“显式 null”，解码后只留下业务类型。

use super::{Deserialize, object, serde_json};
use serde::de::{Deserializer, SeqAccess, Visitor};
use std::{fmt, fs, marker::PhantomData, path::PathBuf};

pub trait Decode: Sized {
    fn decode<'de, D: Deserializer<'de>>(decoder: D) -> Result<Self, D::Error>;
}

pub struct Value<T>(pub T);
impl<'de, T: Decode> Deserialize<'de> for Value<T> {
    fn deserialize<D: Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        T::decode(decoder).map(Self)
    }
}

macro_rules! scalar {
    ($($kind:ty),*) => { $(impl Decode for $kind {
        fn decode<'de, D: Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
            Deserialize::deserialize(decoder)
        }
    })* };
}
#[cfg(feature = "upload")]
scalar!(crate::upload::Config);
scalar!(
    bool,
    i64,
    f64,
    String,
    crate::value::decimal::Decimal,
    crate::value::uuid::Uuid,
    crate::value::Id,
    crate::value::secret::Secret,
    crate::value::calendar::DateTime,
    crate::value::calendar::Date,
    crate::value::calendar::Time,
    crate::value::calendar::Duration
);

impl<T: Decode> Decode for Option<T> {
    fn decode<'de, D: Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        Option::<Value<T>>::deserialize(decoder).map(|value| value.map(|value| value.0))
    }
}
impl<T: Decode> Decode for Vec<T> {
    fn decode<'de, D: Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        struct List<T>(PhantomData<T>);
        impl<'de, T: Decode> Visitor<'de> for List<T> {
            type Value = Vec<T>;
            fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("a configuration list")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut sequence: A) -> Result<Vec<T>, A::Error> {
                let mut values = Vec::new();
                while let Some(value) = sequence.next_element::<Value<T>>()? {
                    values.push(value.0);
                }
                Ok(values)
            }
        }
        decoder.deserialize_seq(List(PhantomData))
    }
}

/// 产物相对自身定位配置；开发运行显式传入项目路径，不把配置值写进构建缓存。
pub fn path(
    arguments: &mut std::iter::Peekable<impl Iterator<Item = String>>,
) -> Result<PathBuf, String> {
    if arguments.peek().is_some_and(|value| value == "--config") {
        arguments.next();
        return arguments
            .next()
            .map(PathBuf::from)
            .ok_or("--config requires a path".into());
    }
    let executable =
        std::env::current_exe().map_err(|error| format!("cannot locate configuration: {error}"))?;
    Ok(executable
        .parent()
        .expect("executable has a parent")
        .join("config/setting.json"))
}

pub fn load<T: Decode>(path: &std::path::Path, sensitive: bool) -> Result<T, String> {
    let input = fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))?;
    let input = zeroize::Zeroizing::new(input);
    let mut decoder = serde_json::Deserializer::from_str(&input);
    let value: Value<T> = object(&mut decoder).map_err(|error| {
        format!(
            "{}: {}",
            path.display(),
            super::decode_error(error, sensitive)
        )
    })?;
    decoder.end().map_err(|error| {
        format!(
            "{}: {}",
            path.display(),
            super::decode_error(error, sensitive)
        )
    })?;
    Ok(value.0)
}
