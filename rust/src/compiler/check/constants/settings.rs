//! 配置声明只建立一次边界合同；读取保留来源，供领域依赖、导航和隐藏参数分析使用。

use super::*;

pub(super) fn analyze(
    declarations: &[ast::Declaration],
    constants: &mut Constants<'_>,
    types: &Types<'_>,
    calls: &calls::Calls<'_>,
) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();
    let fields = declarations
        .iter()
        .filter_map(ast::Declaration::setting)
        .collect::<Vec<_>>();
    let mut keys = HashMap::new();
    let mut invalid = HashSet::new();
    for field in &fields {
        let module = &constants.modules[field.span.source];
        let key = format!(
            "{}.{}.{}.{}.{}",
            if field.private { "adapter" } else { "module" },
            module.component,
            module.domain,
            if field.private {
                module.topic.as_deref().unwrap_or("")
            } else {
                ""
            },
            field.name
        );
        if let Some(previous) = keys.insert(key, field.span) {
            let mut error = Diagnostic::new("C001", "duplicate domain setting", field.span);
            error.related.push((previous, "first declaration".into()));
            diagnostics.push(error);
            invalid.extend([previous, field.span]);
        }
    }
    for field in fields {
        if invalid.contains(&field.span) {
            continue;
        }
        let module = &constants.modules[field.span.source];
        let name = module.qualify(&field.name);
        let checked = (|| {
            names::validate(&field.name, Style::Value, field.span)?;
            if (field.private && module.role != Role::Adapter)
                || (!field.private && !matches!(module.role, Role::App | Role::Domain))
            {
                return Err(Diagnostic::new(
                    "C003",
                    "setting { ... } belongs in adapter; named settings belong in app or domain",
                    field.span,
                ));
            }
            if constants.names.contains_key(&name) || calls.by_name.contains_key(&name) {
                return Err(Diagnostic::new(
                    "C001",
                    "setting cannot share a name with a constant or function",
                    field.span,
                ));
            }
            let field = types.fields(std::slice::from_ref(&field))?.remove(0);
            allowed(&field.kind, &types.definitions, field.span)?;
            Ok(field)
        })();
        match checked {
            Ok(field) => {
                constants
                    .setting_names
                    .insert(name.clone(), constants.settings.len());
                constants.settings.push(Setting {
                    adapter: module.role == Role::Adapter,
                    name,
                    component: module.component.clone(),
                    domain: module.domain.clone(),
                    field,
                });
            }
            Err(error) => diagnostics.push(error),
        }
    }
    diagnostics
}

fn allowed(kind: &Type, definitions: &[Definition], span: Span) -> Result<(), Diagnostic> {
    let mut pending = vec![kind];
    let mut seen = HashSet::new();
    while let Some(kind) = pending.pop() {
        match kind {
            Type::Bool
            | Type::Int
            | Type::Float
            | Type::Decimal
            | Type::Text
            | Type::Secret
            | Type::Uuid
            | Type::Id
            | Type::DateTime
            | Type::Date
            | Type::Time
            | Type::Duration => {}
            Type::Optional(inner) | Type::List(inner) => pending.push(inner),
            Type::Named(index) if seen.insert(*index) => match &definitions[*index].shape {
                Shape::Record(fields) => pending.extend(fields.iter().map(|field| &field.kind)),
                Shape::Choice(variants)
                    if variants.iter().all(|v| !v.error && v.fields.is_empty()) => {}
                _ => {
                    return Err(Diagnostic::new(
                        "C005",
                        "setting requires a plain record or payload-free non-error choice",
                        span,
                    ));
                }
            },
            Type::Named(_) => {}
            _ => {
                return Err(Diagnostic::new(
                    "C005",
                    "setting requires a concrete configuration value type",
                    span,
                ));
            }
        }
    }
    Ok(())
}

impl Checker<'_> {
    pub(in crate::compiler::check) fn setting(
        &mut self,
        name: &str,
        span: Span,
    ) -> Result<Option<Expression>, Diagnostic> {
        let module = &self.constants.modules[span.source];
        let Some(&index) = self.constants.setting_names.get(&module.reference(name)) else {
            return Ok(None);
        };
        if !self.allow_settings {
            return Err(Diagnostic::new("C005", "const cannot read setting", span));
        }
        let setting = &self.constants.settings[index];
        if !module.can_call(&self.constants.modules[setting.field.span.source]) {
            return Err(Diagnostic::new(
                "C003",
                "application role cannot access this setting",
                span,
            ));
        }
        let mut kind = &setting.field.kind;
        while let Type::Optional(inner) | Type::List(inner) = kind {
            kind = inner;
        }
        if let Type::Named(definition) = kind {
            self.types.access(*definition, span)?;
        }
        self.setting_references.push((index, span));
        Ok(Some(Expression {
            kind: ExpressionKind::Setting(index),
            value_type: setting.field.kind.clone(),
            range: setting.field.guaranteed_range(),
            known_bool: None,
            span,
        }))
    }
}
