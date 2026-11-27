//! JSON 只在入口解码一次；复用 Serde 的具名字段、重复键与尾部校验。

pub mod document;
mod input;
pub mod json;
mod output;
pub mod setting;

pub use serde;
use serde::{
    Deserialize, Serialize,
    de::{Deserializer, MapAccess, Visitor, value::MapAccessDeserializer},
};
pub use serde_json;
use std::{fmt, marker::PhantomData};

pub const MAX_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_DEPTH: usize = 64;
pub const MAX_VALUES: usize = 65_536;

pub fn object<'input, Value: Deserialize<'input>, Decoder: Deserializer<'input>>(
    decoder: Decoder,
) -> Result<Value, Decoder::Error> {
    struct Object<Value>(PhantomData<Value>);
    impl<'input, Value: Deserialize<'input>> Visitor<'input> for Object<Value> {
        type Value = Value;
        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a JSON object")
        }
        fn visit_map<Access: MapAccess<'input>>(
            self,
            access: Access,
        ) -> Result<Value, Access::Error> {
            Value::deserialize(MapAccessDeserializer::new(access))
        }
    }
    decoder.deserialize_map(Object(PhantomData))
}

pub fn decode<Value: serde::de::DeserializeOwned>(
    input: &str,
    shallow: bool,
    sensitive: bool,
) -> Result<Value, String> {
    if input.len() > MAX_BYTES {
        return Err("JSON exceeds 16 MiB".into());
    }
    // schema 已证明层数、字节数已证明值数时，不重复扫描或逐值计数。
    let value = if shallow && input.len() <= MAX_VALUES {
        serde_json::from_str(input)
    } else {
        input::decode(input)
    };
    value.map_err(|error| format!("invalid command input: {}", decode_error(error, sensitive)))
}

pub fn decode_dynamic<Value: serde::de::DeserializeOwned>(
    input: &str,
    sensitive: bool,
) -> Result<Value, String> {
    // 不透明子树无法由字段 schema 证明预算；整次输入只在这里验证，子字段直接接收 RawValue。
    document::shape(input).map_err(|error| {
        if sensitive {
            format!(
                "invalid sensitive JSON structure at byte {}",
                error.position
            )
        } else {
            error.to_string()
        }
    })?;
    serde_json::from_str(input)
        .map_err(|error| format!("invalid command input: {}", decode_error(error, sensitive)))
}

pub fn response<Value: Serialize>(data: &Value) -> Result<String, String> {
    json::response_text(|output| output.value(data))
}

pub fn run(application: impl FnOnce() -> Result<String, String>) -> std::process::ExitCode {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(application)) {
        Ok(Ok(response)) => {
            println!("{response}");
            std::process::ExitCode::SUCCESS
        }
        Ok(Err(error)) => {
            eprintln!("{error}");
            std::process::ExitCode::FAILURE
        }
        Err(error) => {
            eprintln!("{}", task_fault(&error));
            std::process::ExitCode::FAILURE
        }
    }
}

/// 入口清理得到的附加故障不能覆盖主业务错误，也不能被成功输出隐藏。
pub fn task_result<T, E: fmt::Display>(
    result: Result<T, crate::task::RunError<E>>,
) -> Result<T, String> {
    let (primary, additional) = match result {
        Ok(value) => return Ok(value),
        Err(crate::task::RunError::Business { error, additional }) => {
            (error.to_string(), additional)
        }
        Err(crate::task::RunError::Fault {
            primary,
            additional,
        }) => (task_fault(&primary), additional),
    };
    let mut message = primary;
    for fault in additional {
        message.push_str("; additional fault: ");
        message.push_str(&task_fault(&fault));
    }
    Err(message)
}

pub(crate) fn task_fault(fault: &crate::task::Fault) -> String {
    if let Some(error) = fault.downcast_ref::<std::io::Error>() {
        return error.to_string();
    }
    if let Some(message) = fault.downcast_ref::<String>() {
        return message.clone();
    }
    if let Some(message) = fault.downcast_ref::<&str>() {
        return (*message).into();
    }
    #[cfg(feature = "database")]
    if let Some(error) = fault.downcast_ref::<crate::database::Error>() {
        return format!("database cleanup failed: {error}");
    }
    match fault.downcast_ref::<&'static crate::value::FaultInfo>() {
        Some(info) => info.to_string(),
        None => "native command fault".into(),
    }
}

// Serde 的类型错误可能带原始值；敏感入口只报告错误类别与精确位置。
pub(super) fn decode_error(error: serde_json::Error, sensitive: bool) -> String {
    if sensitive {
        format!(
            "invalid sensitive input ({:?}) at line {} column {}",
            error.classify(),
            error.line(),
            error.column()
        )
    } else {
        error.to_string()
    }
}
