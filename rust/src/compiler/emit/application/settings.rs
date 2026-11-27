//! 配置形状在编译期展开；启动解码后直接移入 Settings，函数读取不做路径查找。

mod adapters;
use super::*;
use crate::compiler::emit::AppendCode;
use std::collections::BTreeMap;

pub(super) fn emit(program: &Program, web: bool, text: &mut String) {
    if !program.has_config() && !web {
        return;
    }
    let mut pending = program
        .settings
        .iter()
        .map(|setting| &setting.field.kind)
        .collect::<Vec<_>>();
    let mut seen = BTreeSet::new();
    while let Some(kind) = pending.pop() {
        match kind {
            Type::Optional(inner) | Type::List(inner) => pending.push(inner),
            Type::Named(index) if seen.insert(*index) => {
                let definition = &program.definitions[*index];
                let name = symbol(&definition.name);
                match &definition.shape {
                    Shape::Record(fields) => {
                        wire::setting(&name, fields, program, text);
                        pending.extend(fields.iter().map(|field| &field.kind));
                    }
                    Shape::Choice(variants) => wire::choice_decode(&name, variants, text, true),
                }
            }
            _ => {}
        }
    }
    let mut components = BTreeMap::<&str, BTreeMap<&str, Vec<(usize, &Setting)>>>::new();
    for (index, setting) in program
        .settings
        .iter()
        .enumerate()
        .filter(|(_, setting)| !setting.adapter)
    {
        components
            .entry(&setting.component)
            .or_default()
            .entry(&setting.domain)
            .or_default()
            .push((index, setting));
    }
    let shared = program.shared_settings(None) || web;
    if shared {
        text.push_str("pub type Settings = std::sync::Arc<SettingValues>;\n");
    }
    text.append_code(format_args!(
        "pub struct {} {{\n",
        if shared { "SettingValues" } else { "Settings" }
    ));
    for (index, setting) in program
        .settings
        .iter()
        .enumerate()
        .filter(|(i, _)| !program.selected_setting(*i))
    {
        text.append_code(format_args!(
            "f{index}: {},\n",
            types::name(&setting.field.kind, Storage::Owned, program)
        ));
    }
    for group in program.adapter_groups().keys() {
        let name = symbol(group);
        text.append_code(format_args!("a_{name}:Adapter_{name},\n"));
    }
    let database_setup = program.database_setup(web);
    if database_setup {
        text.push_str("database: SettingDatabases, tenant: Option<dever_runtime::auth::tenant::Settings>, pub root: std::path::PathBuf,\n");
    }
    if !program.jobs.is_empty() {
        text.push_str("job:dever_runtime::job::Config,\n");
    }
    if !program.http.is_empty() || web {
        text.push_str("api:dever_runtime::api::Config,\n");
    }
    let standalone_files = program.stages_files() && program.http.is_empty() && !web;
    if standalone_files {
        text.push_str("upload:std::sync::Arc<dever_runtime::upload::Config>,\n");
    }
    text.push_str("}\n");
    let mut root_fields = Vec::new();
    let mut assignments = String::new();
    for (component_index, (component, domains)) in components.iter().enumerate() {
        let mut component_fields = Vec::new();
        for (domain_index, (domain, settings)) in domains.iter().enumerate() {
            let name = format!("Setting_{}", symbol(&format!("{component}.{domain}")));
            let fields = settings
                .iter()
                .map(|(_, setting)| setting.field.clone())
                .collect::<Vec<_>>();
            text.append_code(format_args!("struct {name} {{\n"));
            for (index, field) in fields.iter().enumerate() {
                text.append_code(format_args!(
                    "f{index}: {},\n",
                    types::name(&field.kind, Storage::Owned, program)
                ));
            }
            text.push_str("}\n");
            wire::setting(&name, &fields, program, text);
            component_fields.push((*domain, name));
            for (field_index, (index, _)) in settings.iter().enumerate() {
                assignments.append_code(format_args!(
                    "f{index}: config.f0.f{component_index}.f{domain_index}.f{field_index},\n"
                ));
            }
        }
        let name = format!("Setting_{}", symbol(component));
        group(&name, &component_fields, text);
        root_fields.push((*component, name));
    }
    let mut root = Vec::new();
    if !components.is_empty() {
        group("SettingModules", &root_fields, text);
        root.push(("module", "SettingModules".into()));
    }
    if standalone_files {
        group(
            "SettingFileStorage",
            &[("upload", "dever_runtime::upload::Config".into())],
            text,
        );
        assignments.append_code(format_args!("upload:{{ let mut upload=config.f{}.f0; upload.bind(path)?; std::sync::Arc::new(upload) }},\n",root.len()));
        root.push(("http", "SettingFileStorage".into()));
    }
    adapters::emit(program, text, &mut assignments, &mut root);
    if database_setup {
        group(
            "SettingDatabases",
            &program
                .databases()
                .into_iter()
                .map(|name| (name, "dever_runtime::database::config::Config".into()))
                .collect::<Vec<_>>(),
            text,
        );
        assignments.append_code(format_args!("database: config.f{}, tenant:config.tenant, root: path.parent().and_then(|p| p.parent()).ok_or(\"configuration must be in an application config directory\")?.to_path_buf(),\n", root.len()));
        root.push(("database", "SettingDatabases".into()));
    }
    if !program.jobs.is_empty() {
        assignments.append_code(format_args!("job:config.f{},\n", root.len()));
        root.push(("job", "dever_runtime::job::Config".into()));
    }
    record(
        "SettingRoot",
        &root,
        !program.http.is_empty() || web,
        database_setup,
        text,
    );
    if !program.http.is_empty() || web {
        super::http::settings(program, web, &mut assignments);
    }
    let sensitive = !program.http.is_empty()
        || program
            .settings
            .iter()
            .any(|setting| program.sensitive(&setting.field.kind));
    let (constructor, close) = if shared {
        ("std::sync::Arc::new(SettingValues", ")")
    } else {
        ("Settings", "")
    };
    text.append_code(format_args!("fn load_settings(path: &std::path::Path) -> Result<Settings, String> {{ let config: SettingRoot = wire::setting::load(path, {sensitive})?; Ok({constructor} {{ {assignments} }}{close}) }}\n"));
}

fn group(name: &str, fields: &[(&str, String)], text: &mut String) {
    record(name, fields, false, false, text);
}
fn record(name: &str, fields: &[(&str, String)], api: bool, tenant: bool, text: &mut String) {
    let database = name == "SettingDatabases";
    text.append_code(format_args!("struct {name} {{\n"));
    for (index, (_, kind)) in fields.iter().enumerate() {
        text.append_code(format_args!("f{index}: {kind},\n"));
    }
    if database {
        text.push_str("create:bool,\n");
    }
    if tenant {
        text.push_str("tenant:Option<dever_runtime::auth::tenant::Settings>,\n");
    }
    if api {
        text.push_str("api:dever_runtime::api::Settings,\n");
    }
    text.push_str("}\n#[derive(serde::Deserialize)]\n#[serde(crate = \"dever_runtime::wire::serde\", deny_unknown_fields)]\n");
    text.append_code(format_args!("struct Decode_{name} {{\n"));
    for (index, (field, kind)) in fields.iter().enumerate() {
        text.append_code(format_args!(
            "#[serde(rename = {field:?})] f{index}: wire::setting::Value<{kind}>,\n"
        ));
    }
    if name == "SettingRoot" {
        text.push_str("#[serde(default)] package: Option<serde::de::IgnoredAny>,\n");
    }
    if database {
        text.push_str("#[serde(default)] create:bool,\n");
    }
    if tenant {
        text.push_str("tenant:Option<dever_runtime::auth::tenant::Settings>,\n");
    }
    if api {
        text.push_str("#[serde(flatten)] api:dever_runtime::api::Settings,\n");
    }
    text.append_code(format_args!("}}\nimpl wire::setting::Decode for {name} {{ fn decode<'de, D: serde::Deserializer<'de>>(decoder: D) -> Result<Self, D::Error> {{ let value: Decode_{name} = wire::object(decoder)?; Ok(Self {{\n"));
    for index in 0..fields.len() {
        text.append_code(format_args!("f{index}: value.f{index}.0,\n"));
    }
    if database {
        text.push_str("create:value.create,\n");
    }
    if tenant {
        text.push_str("tenant:value.tenant,\n");
    }
    if api {
        text.push_str("api:value.api,\n");
    }
    text.push_str("}) } }\n");
}
