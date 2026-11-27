//! UUID 保持 16 字节值表示；只接受既有的带连字符标准形式。
use uuid::Uuid as NativeUuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Uuid(NativeUuid);

impl Uuid {
    pub fn parse(value: &str) -> Option<Self> {
        if value.len() != 36 {
            return None;
        }
        NativeUuid::try_parse(value).ok().map(Self)
    }
}

impl std::fmt::Display for Uuid {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0.hyphenated(), output)
    }
}

#[cfg(feature = "wire")]
impl serde::Serialize for Uuid {
    fn serialize<S: serde::Serializer>(&self, encoder: S) -> Result<S::Ok, S::Error> {
        encoder.collect_str(self)
    }
}

#[cfg(feature = "wire")]
impl<'de> serde::Deserialize<'de> for Uuid {
    fn deserialize<D: serde::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {
        struct UuidText;
        impl<'de> serde::de::Visitor<'de> for UuidText {
            type Value = Uuid;
            fn expecting(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                output.write_str("a UUID string in 8-4-4-4-12 form")
            }
            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Uuid, E> {
                Uuid::parse(value)
                    .ok_or_else(|| E::custom("Uuid must use the canonical 8-4-4-4-12 form"))
            }
        }
        decoder.deserialize_str(UuidText)
    }
}

impl From<NativeUuid> for Uuid {
    fn from(value: NativeUuid) -> Self {
        Self(value)
    }
}
impl From<Uuid> for NativeUuid {
    fn from(value: Uuid) -> Self {
        value.0
    }
}
