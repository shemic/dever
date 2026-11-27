//! serde 按 use 选择配置类型；未选实现没有配置实例，也不会读取其私有字段。
use super::*;
use crate::compiler::emit::AppendCode;
pub(super) fn emit(
    program: &Program,
    text: &mut String,
    assignments: &mut String,
    root: &mut Vec<(&str, String)>,
) {
    let mut adapters = Vec::new();
    for (index, setting) in program
        .settings
        .iter()
        .enumerate()
        .filter(|(i, s)| s.adapter && !program.selected_setting(*i))
    {
        let name = format!("{}.{}", setting.component, setting.domain);
        let wrapper = format!("SettingAdapter_{}", symbol(&name));
        group(
            &wrapper,
            &[(
                "setting",
                types::name(&setting.field.kind, Storage::Owned, program),
            )],
            text,
        );
        assignments.append_code(format_args!(
            "f{index}:config.f{}.f{}.f0,\n",
            root.len(),
            adapters.len()
        ));
        adapters.push((name, wrapper));
    }
    for (group_name, dispatch) in program.adapter_groups() {
        let name = symbol(group_name);
        text.append_code(format_args!("enum Adapter_{name} {{\n"));
        for (index, variant) in dispatch.variants.iter().enumerate() {
            text.append_code(format_args!("V{index}"));
            if let Some(setting) = variant.setting {
                let kind = types::name(
                    &program.settings[setting].field.kind,
                    Storage::Owned,
                    program,
                );
                let kind = if program.shared_settings(Some(setting)) {
                    format!("std::sync::Arc<{kind}>")
                } else {
                    kind
                };
                text.append_code(format_args!("({kind})"));
            }
            text.push(',');
        }
        text.push_str("}\n#[derive(serde::Deserialize)]\n#[serde(crate=\"dever_runtime::wire::serde\", tag=\"use\", content=\"setting\", deny_unknown_fields)]\n");
        text.append_code(format_args!("enum DecodeAdapter_{name} {{\n"));
        for (index, variant) in dispatch.variants.iter().enumerate() {
            text.append_code(format_args!("#[serde(rename={:?})] V{index}", variant.name));
            if let Some(setting) = variant.setting {
                text.append_code(format_args!(
                    "(wire::setting::Value<{}>)",
                    types::name(
                        &program.settings[setting].field.kind,
                        Storage::Owned,
                        program
                    )
                ));
            }
            text.push(',');
        }
        text.append_code(format_args!("}}\nimpl wire::setting::Decode for Adapter_{name} {{ fn decode<'de,D:serde::Deserializer<'de>>(decoder:D)->Result<Self,D::Error> {{ Ok(match wire::object::<DecodeAdapter_{name},D>(decoder)? {{\n"));
        for (index, variant) in dispatch.variants.iter().enumerate() {
            if let Some(setting) = variant.setting {
                let value = if program.shared_settings(Some(setting)) {
                    "std::sync::Arc::new(value.0)"
                } else {
                    "value.0"
                };
                text.append_code(format_args!(
                    "DecodeAdapter_{name}::V{index}(value)=>Self::V{index}({value}),\n"
                ));
            } else {
                text.append_code(format_args!(
                    "DecodeAdapter_{name}::V{index}=>Self::V{index},\n"
                ));
            }
        }
        text.push_str("}) } }\n");
        assignments.append_code(format_args!(
            "a_{name}:config.f{}.f{},\n",
            root.len(),
            adapters.len()
        ));
        adapters.push((group_name.into(), format!("Adapter_{name}")));
    }
    if !adapters.is_empty() {
        group(
            "SettingAdapters",
            &adapters
                .iter()
                .map(|(name, kind)| (name.as_str(), kind.clone()))
                .collect::<Vec<_>>(),
            text,
        );
        root.push(("adapter", "SettingAdapters".into()));
    }
}
