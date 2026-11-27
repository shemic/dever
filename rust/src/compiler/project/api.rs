//! 合同只保存稳定声明和真实入口，不保存源码路径、内部编号或函数体。
use super::{Project, Role};
use crate::compiler::{format, model::*};
use crate::syntax::ast;
use std::{collections::BTreeSet, fs, io};

impl Project {
    pub fn data_metadata(&self, program: &Program) -> serde_json::Value {
        use serde_json::{Map, Value, json};
        let mut models = Map::new();
        let mut pending = BTreeSet::new();
        for definition in &program.definitions {
            let Some(model) = &definition.model else {
                continue;
            };
            let mut fields = Map::new();
            for field in definition.columns().iter().filter(|field| !field.private) {
                let storage = field.model.as_deref();
                let mut meta = json!({"type": self.api_label(&field.kind, program, &mut pending)});
                if let Some(name) = storage.and_then(|m| m.display_name.as_ref()) {
                    meta["name"] = json!(name);
                }
                if let Some(description) = storage.and_then(|m| m.description.as_ref()) {
                    meta["description"] = json!(description);
                }
                if let Some(length) = storage.and_then(|m| m.length) {
                    meta["length"] = json!(length);
                }
                let kind = if let Type::Optional(inner) = &field.kind {
                    inner.as_ref()
                } else {
                    &field.kind
                };
                if let Some(range) = field.range
                    && let (numeric::Number::Int(min), numeric::Number::Int(max)) =
                        (range.minimum, range.maximum)
                {
                    if min != i64::MIN {
                        meta["minimum"] = json!(min);
                    }
                    if max != i64::MAX {
                        meta["maximum"] = json!(max);
                    }
                }
                if let Type::Named(id) = kind
                    && let Shape::Choice(choices) = &program.definitions[*id].shape
                    && choices.iter().all(|c| c.fields.is_empty() && !c.error)
                {
                    meta["options"] = Value::Array(choices.iter().map(|c| json!({"value":c.name,"label":c.display_name.as_ref().unwrap_or(&c.name)})).collect());
                }
                fields.insert(field.name.clone(), meta);
            }
            let mut metadata = json!({"fields": fields});
            if let Some(name) = &model.display_name {
                metadata["name"] = json!(name);
            }
            models.insert(definition.name.clone(), metadata);
        }
        Value::Object(models)
    }

    pub fn api_snapshot(&self, program: &Program) -> String {
        let mut lines = BTreeSet::from(["dever-api 6".to_owned()]);
        let mut pending = BTreeSet::new();
        for declaration in &self.declarations {
            let module = &self.modules[declaration.span().source];
            if module.bundled_library() {
                continue;
            }
            match declaration {
                ast::Declaration::Constant(value) if module.role == Role::App => {
                    let mut value = value.clone();
                    if let Some(kind) = &mut value.kind {
                        self.api_type(kind, program, &mut pending);
                    }
                    lines.insert(format::constant(&value, &module.qualify(&value.name)));
                }
                ast::Declaration::Function(function)
                    if matches!(module.role, Role::App | Role::Port) =>
                {
                    let mut function = function.clone();
                    for field in function.inputs.iter_mut().chain(&mut function.outputs) {
                        self.api_type(&mut field.kind, program, &mut pending);
                    }
                    if let Some(kind) = &mut function.fails {
                        self.api_type(kind, program, &mut pending);
                    }
                    lines.insert(format::header(&function, &module.qualify(&function.name)));
                    // 普通函数的实际错误和效果也是调用合同；模板保留原静态 handler 签名。
                    if let Some(checked) = program.functions.iter().find(|f| {
                        f.signature.span == function.span
                            && f.signature.name == module.qualify(&function.name)
                    }) {
                        let errors = checked
                            .failures
                            .iter()
                            .map(|failure| match failure {
                                Failure::Api(error) => format!("{error:?}"),
                                Failure::Choice(index, variant) => {
                                    pending.insert(*index);
                                    let definition = &program.definitions[*index];
                                    let Shape::Choice(variants) = &definition.shape else {
                                        unreachable!()
                                    };
                                    format!("{}.{}", definition.name, variants[*variant].name)
                                }
                            })
                            .collect::<BTreeSet<_>>();
                        lines.insert(format!(
                            "contract {} errors={errors:?} effects={:?}",
                            checked.signature.name, checked.effects
                        ));
                    }
                }
                ast::Declaration::Type(value)
                    if matches!(module.role, Role::App | Role::Model | Role::Port) =>
                {
                    if let Some(index) = program
                        .definitions
                        .iter()
                        .position(|d| d.name == module.qualify(&value.name))
                    {
                        pending.insert(index);
                    }
                }
                _ => {}
            }
        }
        for command in &program.commands {
            lines.insert(format!(
                "{}cmd {} = {}",
                if command.long { "long " } else { "" },
                command.name,
                program.functions[command.function].signature.name
            ));
        }
        for entry in &program.http {
            let target = &program.functions[entry.function].signature;
            let detail = entry.rest.as_ref().is_some_and(|r| r.detail);
            lines.insert(format!(
                "{:?} {}{} {}{} = {} action={}",
                entry.access,
                if entry.long { "long " } else { "" },
                entry.method,
                entry.path,
                if detail { "/{id}" } else { "" },
                target.name,
                entry.action
            ));
            if let Some(rest) = &entry.rest {
                pending.insert(rest.record);
                let Shape::Record(fields) = &program.definitions[rest.record].shape else {
                    unreachable!()
                };
                let owner = rest.owner.map(|(field, user)| (&fields[field].name, user));
                let search = rest.search.map(|(field, _)| &fields[field].name);
                lines.insert(format!(
                    "rest {} {} input=({}) owner={owner:?} search={search:?}",
                    entry.method,
                    entry.path,
                    target
                        .inputs
                        .iter()
                        .map(|f| f.name.as_str())
                        .collect::<Vec<_>>()
                        .join(",")
                ));
            }
        }
        for job in &program.jobs {
            lines.insert(format!(
                "{}job {}({}) = {} database={:?} retry={} timeout={} schedule={:?}",
                if job.long { "long " } else { "" },
                job.name,
                self.api_fields(&job.inputs, program, &mut pending),
                job.target,
                job.database,
                job.retries,
                job.timeout_ms,
                job.cron
            ));
        }
        let mut visited = BTreeSet::new();
        while let Some(index) = pending.pop_first() {
            if !visited.insert(index) {
                continue;
            }
            let definition = &program.definitions[index];
            let shape = match &definition.shape {
                Shape::Record(fields) => format!(
                    "record private={} {{{}}}",
                    fields.iter().any(|f| f.private),
                    self.api_fields(fields, program, &mut pending)
                ),
                Shape::Choice(variants) => variants
                    .iter()
                    .map(|variant| {
                        format!(
                            "{}{}({}) label={:?}",
                            if variant.error { "error " } else { "" },
                            variant.name,
                            self.api_fields(&variant.fields, program, &mut pending),
                            variant.label
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(" | "),
            };
            lines.insert(format!("type {} {shape}", definition.name));
            if let Some(model) = &definition.model {
                lines.insert(format!(
                    "storage {} global={} database={:?}",
                    definition.name, model.global, model.database
                ));
                let Shape::Record(fields) = &definition.shape else {
                    unreachable!()
                };
                for relation in &model.relations {
                    if fields[relation.field].private {
                        continue;
                    }
                    let target = &program.definitions[relation.target];
                    let key = if relation.many {
                        &target.columns()[relation.key]
                    } else {
                        &fields[relation.key]
                    };
                    pending.insert(relation.target);
                    lines.insert(format!(
                        "relation {}.{} target={} key={} many={}",
                        definition.name,
                        fields[relation.field].name,
                        target.name,
                        key.name,
                        relation.many
                    ));
                }
            }
        }
        lines.into_iter().collect::<Vec<_>>().join("\n") + "\n"
    }

    pub fn check_tenant_access(&self, program: &Program) -> Result<(), Box<dyn std::error::Error>> {
        let Some((entry, span)) = program
            .http
            .iter()
            .find_map(|entry| entry.tenant_model.map(|span| (entry, span)))
        else {
            return Ok(());
        };
        let path = self.setting_path();
        let file = match fs::File::open(&path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        #[derive(serde::Deserialize)]
        struct TenantMode {
            tenant: Option<serde::de::IgnoredAny>,
        }
        let settings: TenantMode = serde_json::from_reader(io::BufReader::new(file))
            .map_err(|error| format!("{}: {error}", path.display()))?;
        if settings.tenant.is_some() {
            let error =
                crate::syntax::diagnostic::Diagnostic::new("C014", entry.tenant_error(), span);
            return Err(error.render(&self.sources[span.source]).into());
        }
        Ok(())
    }

    pub fn check_api(&self, program: &Program) -> Result<(), Box<dyn std::error::Error>> {
        if self.root.is_file() {
            return Ok(());
        }
        let path = self.root.join("dever.api");
        let baseline = match fs::read_to_string(&path) {
            Ok(value) => value,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        let lines = |text: &str| {
            text.lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect::<BTreeSet<_>>()
        };
        let expected = lines(&baseline);
        if !expected.contains("dever-api 6") {
            return Err(format!("{}: expected dever-api 6", path.display()).into());
        }
        let actual = lines(&self.api_snapshot(program));
        if actual == expected {
            return Ok(());
        }
        let mut changes = vec![format!(
            "{}: public API differs from the approved baseline:",
            path.display()
        )];
        changes.extend(expected.difference(&actual).map(|line| format!("- {line}")));
        changes.extend(actual.difference(&expected).map(|line| format!("+ {line}")));
        changes.push("run dever api <project> --output <new-file> and review the changes".into());
        Err(changes.join("\n").into())
    }

    fn api_type(&self, kind: &mut ast::TypeRef, program: &Program, pending: &mut BTreeSet<usize>) {
        let module = &self.modules[kind.span.source];
        let qualified = module.reference(&kind.name);
        if let Some(index) = program.definitions.iter().position(|d| d.name == qualified) {
            pending.insert(index);
            kind.name = qualified;
        } else if kind.name.ends_with(".id") {
            kind.name = qualified;
        }
        for argument in &mut kind.arguments {
            self.api_type(argument, program, pending);
        }
        if let Some(handler) = &mut kind.handler {
            for field in handler.inputs.iter_mut().chain(&mut handler.outputs) {
                self.api_type(&mut field.kind, program, pending);
            }
        }
    }

    fn api_fields(
        &self,
        fields: &[Field],
        program: &Program,
        pending: &mut BTreeSet<usize>,
    ) -> String {
        fields
            .iter()
            .filter(|f| !f.private)
            .map(|field| {
                let kind = self.api_label(&field.kind, program, pending);
                // 存储修饰直接复用规范声明，默认值和 REST 来源变化不能静默通过。
                let storage = self
                    .declarations
                    .iter()
                    .find_map(|declaration| {
                        let ast::Declaration::Type(value) = declaration else {
                            return None;
                        };
                        let ast::TypeBody::Record(fields) = &value.body else {
                            return None;
                        };
                        fields
                            .iter()
                            .find(|f| f.span == field.span && f.name == field.name)
                    })
                    .filter(|f| {
                        f.modifiers
                            .iter()
                            .any(|(k, _)| !matches!(k.as_str(), "name" | "description"))
                            || !f.kind.parameters.is_empty()
                    })
                    .map(|field| {
                        let mut field = field.clone();
                        field
                            .modifiers
                            .retain(|(k, _)| !matches!(k.as_str(), "name" | "description"));
                        self.api_type(&mut field.kind, program, pending);
                        format::field(&field)
                    });
                format!(
                    "{}:{kind} range={:?} storage={storage:?}",
                    field.name, field.range
                )
            })
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn api_label(&self, kind: &Type, program: &Program, pending: &mut BTreeSet<usize>) -> String {
        match kind {
            Type::Named(index) => {
                let definition = &program.definitions[*index];
                if definition.related {
                    let Shape::Choice(variants) = &definition.shape else {
                        unreachable!()
                    };
                    return format!(
                        "Related<{}>",
                        self.api_label(&variants[1].fields[0].kind, program, pending)
                    );
                }
                pending.insert(*index);
                program.definitions[*index].name.clone()
            }
            Type::ModelId(source) => format!("{}.id", self.modules[*source].identity()),
            Type::Optional(inner) => format!("{}?", self.api_label(inner, program, pending)),
            Type::List(inner)
            | Type::Stream(inner)
            | Type::AsyncStream(inner)
            | Type::Channel(inner) => {
                let name = match kind {
                    Type::List(_) => "List",
                    Type::Stream(_) => "Stream",
                    Type::AsyncStream(_) => "AsyncStream",
                    _ => "Channel",
                };
                format!("{name}<{}>", self.api_label(inner, program, pending))
            }
            Type::Map(key, value) | Type::MapEntry(key, value) => format!(
                "{}<{},{}>",
                if matches!(kind, Type::Map(_, _)) {
                    "Map"
                } else {
                    "MapEntry"
                },
                self.api_label(key, program, pending),
                self.api_label(value, program, pending)
            ),
            _ => format!("{kind:?}"),
        }
    }
}
