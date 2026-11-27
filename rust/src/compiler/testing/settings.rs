//! 测试只读取显式夹具；数据库和 Job 资源由运行器提供，不能指向业务实例。
use super::*;
use serde::{
    Deserialize, Serialize,
    de::{MapAccess, Visitor},
};
use serde_json::{Map, Value, value::RawValue};
use std::collections::BTreeMap;

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Inputs {
    #[serde(skip_serializing_if = "Option::is_none")]
    module: Option<Box<RawValue>>,
    #[serde(
        default,
        deserialize_with = "adapters",
        skip_serializing_if = "Option::is_none"
    )]
    adapter: Option<BTreeMap<String, Box<RawValue>>>,
}

#[derive(Serialize)]
struct Configuration {
    #[serde(flatten)]
    inputs: Inputs,
    #[serde(skip_serializing_if = "Option::is_none")]
    database: Option<Map<String, Value>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    http: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    job: Option<Value>,
}

pub(super) fn configuration(program: &Program, project: &Project) -> Result<Vec<u8>> {
    let path = project.root.join("test/setting.json");
    let mut inputs: Inputs = match fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map_err(|error| format!("{}: {error}", path.display()))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Inputs::default(),
        Err(error) => return Err(error.into()),
    };
    if let Some(adapters) = &mut inputs.adapter {
        for declaration in &project.declarations {
            if let ast::Declaration::Function(function) = declaration {
                let module = &project.modules[function.span.source];
                if module.role == Role::Test && function.name.starts_with("port.") {
                    adapters.remove(&format!("{}.{}", module.component, module.domain));
                }
            }
        }
        if adapters.is_empty() {
            inputs.adapter = None;
        }
    }
    let database =
        program.database_setup(false).then(|| {
            program.databases().iter().enumerate().map(|(index, name)| {
            (name.to_string(), serde_json::json!({
                "type":"sqlite","path":format!("data/{index}.sqlite"),"max_connections":2
            }))
        }).collect()
        });
    let job = (!program.jobs.is_empty()).then(|| {
        serde_json::json!({
            "workers":1,"lease_ms":7200000
        })
    });
    Ok(serde_json::to_vec(&Configuration {
        inputs,
        http: program
            .stages_files()
            .then(|| serde_json::json!({"upload":{"directory":"../data"}})),
        database,
        job,
    })?)
}

// 只裁掉本用例 fake 的配置；其余原文交给既有解码器，不通过 Value 吞掉重复键。
fn adapters<'de, D: serde::Deserializer<'de>>(
    decoder: D,
) -> std::result::Result<Option<BTreeMap<String, Box<RawValue>>>, D::Error> {
    struct AdapterInputs;
    impl<'de> Visitor<'de> for AdapterInputs {
        type Value = BTreeMap<String, Box<RawValue>>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an adapter configuration object")
        }
        fn visit_map<M: MapAccess<'de>>(
            self,
            mut map: M,
        ) -> std::result::Result<Self::Value, M::Error> {
            let mut values = BTreeMap::new();
            while let Some((name, value)) = map.next_entry::<String, Box<RawValue>>()? {
                if values.insert(name, value).is_some() {
                    return Err(serde::de::Error::custom("duplicate adapter configuration"));
                }
            }
            Ok(values)
        }
    }
    decoder.deserialize_map(AdapterInputs).map(Some)
}
