//! Secret 只向运行库的具名操作开放字节；不实现比较、输出或普通文本转换。

use std::fmt;
use zeroize::Zeroizing;

#[derive(Clone)]
pub struct Secret {
    pub(crate) bytes: Zeroizing<Vec<u8>>,
}

impl Secret {
    pub fn from_input(bytes: Vec<u8>) -> Self {
        Self {
            bytes: Zeroizing::new(bytes),
        }
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        output.write_str("Secret([REDACTED])")
    }
}

#[cfg(feature = "wire")]
impl<'de> serde::Deserialize<'de> for Secret {
    fn deserialize<D: serde::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        String::deserialize(decoder).map(|value| Self::from_input(value.into_bytes()))
    }
}
