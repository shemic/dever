//! 循环一次绑定来源和元素，各输出独立计算；输出不是可供其他行读取的局部变量。

mod filters;

use super::*;
use crate::syntax::names::{self, Style};

pub(in crate::compiler::check) fn check(
    checker: &mut Checker<'_>,
    fields: &[Field],
    iteration: &ast::Loop,
) -> Result<Loop, Diagnostic> {
    names::validate(&iteration.item, Style::Value, iteration.item_span)?;
    if checker.names.contains_key(&iteration.item)
        || fields.iter().any(|f| f.name == iteration.item)
    {
        return Err(Diagnostic::new(
            "C005",
            "loop item cannot shadow inputs or outputs",
            iteration.item_span,
        ));
    }
    let (source, kind) = super::iteration_source::check(checker, &iteration.source)?;
    let parallel = parallel(checker, iteration)?;
    let range = matches!(source, LoopSource::Bytes(_)).then_some(numeric::Range {
        minimum: numeric::Number::Int(0),
        maximum: numeric::Number::Int(255),
    });
    let item = checker.bind(
        iteration.item.clone(),
        kind,
        range,
        None,
        iteration.item_span,
    );
    let mut headers = Vec::new();
    for filter in &iteration.filters {
        let value = infallible(checker, filter, None)?;
        headers.push(value);
    }
    let mut outputs = HashSet::new();
    let mut rows = Vec::new();
    let names = checker.names.clone();
    for row in &iteration.rows {
        checker.names.clone_from(&names);
        checker.ranges.clear();
        checker.bools.clear();
        checker.variants.clear();
        let output = row
            .output
            .as_ref()
            .map(|name| {
                let index = fields.iter().position(|f| f.name == *name).ok_or_else(|| {
                    Diagnostic::new("C005", "loop row must name a declared output", row.span)
                })?;
                if !outputs.insert(index) {
                    return Err(Diagnostic::new("C005", "duplicate loop output", row.span));
                }
                Ok(index)
            })
            .transpose()?;
        let field = output.map(|index| &fields[index]);
        if output.is_none()
            && (!fields.is_empty() || iteration.rows.len() != 1 || row.aggregate != Aggregate::Do)
        {
            return Err(Diagnostic::new(
                "C005",
                "zero-output loop requires exactly one '-' do row",
                row.span,
            ));
        }
        checker.names.remove(&iteration.item);
        let seed = row
            .fold
            .as_ref()
            .map(|fold| {
                let field = field.ok_or_else(|| {
                    Diagnostic::new("C005", "fold requires a declared output", row.span)
                })?;
                checker
                    .field_value(&fold.seed, field)
                    .map(|seed| (fold, field, seed))
            })
            .transpose()?;
        let take = take_limit(checker, row)?;
        checker.names.insert(iteration.item.clone(), item);
        let guard = row
            .guard
            .as_ref()
            .map(|(selector, branch)| {
                let value = infallible(checker, selector, Some(&Type::Bool))?;
                let condition = ast::Condition {
                    alternatives: vec![ast::Pattern::Literal(ast::Literal::Bool(*branch))],
                    span: selector.span,
                };
                Ok::<_, Diagnostic>((condition, value))
            })
            .transpose()?;
        let conditions = row
            .conditions
            .iter()
            .zip(&headers)
            .chain(guard.as_ref().map(|(c, v)| (c, v)));
        let (filters, bound) = filters::check(checker, fields, conditions)?;
        let sort = sort_keys(checker, row)?;
        let expected = aggregate_type(row, field.map(|f| &f.kind), &checker.locals[item].kind)?;
        let (fold, value) = if let Some((source, field, seed)) = seed {
            let (fold, value) = super::fold::check(checker, source, row, field, seed, &bound)?;
            (Some(fold), Some(value))
        } else {
            (
                None,
                row.value
                    .as_ref()
                    .map(|value| checker.expression(value, expected))
                    .transpose()?,
            )
        };
        let element =
            matches!(row.aggregate, Aggregate::Group | Aggregate::Index).then(|| Expression {
                kind: ExpressionKind::Variable(item),
                value_type: checker.locals[item].kind.clone(),
                range: None,
                known_bool: None,
                span: row.span,
            });
        if row.aggregate == Aggregate::Index {
            checker
                .failures
                .insert(Failure::Choice(COLLECTION_ERROR, 0));
        }
        if row.aggregate == Aggregate::Do {
            let module = checker.calls.functions[checker.caller].span.source;
            // 与 flow 的动作行相同：真实失败必须传播，纯无用结果不能藏在 do 中。
            if checker.types.module(module).role == Role::Domain {
                return Err(Diagnostic::new(
                    "C003",
                    "loop do belongs in app or adapter",
                    row.span,
                ));
            }
            let value = value.as_ref().expect("parsed do call");
            let call = matches!(
                row.value.as_ref().unwrap().kind,
                ast::ExpressionKind::Call(..)
            );
            let fallible = matches!(value.kind, ExpressionKind::Call(target, _) if !checker.functions[target].as_ref().expect("checked target").failures.is_empty());
            if !call
                || (!matches!(value.value_type, Type::Unit | Type::Never)
                    && !fallible
                    && value.effects(checker.functions).pure())
            {
                return Err(Diagnostic::new(
                    "C005",
                    "loop do requires a call; discarding a pure infallible value is unused computation",
                    row.span,
                ));
            }
        }
        if let Some(field) = field
            && let Some(required) = field.range
            && fold.is_none()
        {
            let actual = match row.aggregate {
                Aggregate::Count | Aggregate::Do => numeric::Range {
                    minimum: numeric::Number::Int(0),
                    maximum: numeric::Number::Int(i64::MAX),
                },
                _ => numeric::Range::full(&field.kind),
            };
            if !required.contains(actual) {
                return Err(Diagnostic::new(
                    "C008",
                    "cannot prove numeric range for loop output including empty input",
                    row.span,
                ));
            }
        }
        rows.push(LoopRow {
            output,
            filters,
            take,
            sort,
            aggregate: row.aggregate,
            value,
            element,
            fold,
            span: row.span,
        });
    }
    if outputs.len() != fields.len() {
        return Err(Diagnostic::new(
            "C005",
            "every loop output requires one row",
            iteration.item_span,
        ));
    }
    Ok(Loop {
        source,
        parallel,
        item,
        rows,
    })
}

fn infallible(
    checker: &mut Checker<'_>,
    source: &ast::Expression,
    expected: Option<&Type>,
) -> Result<Expression, Diagnostic> {
    // 独立收集效果，不能因来源或其他行已有同类失败而漏报。
    let failures = std::mem::take(&mut checker.failures);
    let unknown = std::mem::replace(&mut checker.unknown_failures, false);
    let value = checker.expression(source, expected)?;
    super::super::effects::pure(&value, checker.functions)?;
    if !checker.failures.is_empty() || checker.unknown_failures {
        return Err(Diagnostic::new(
            "C005",
            "loop filter or limit must not propagate a business failure",
            source.span,
        ));
    }
    checker.failures = failures;
    checker.unknown_failures = unknown;
    Ok(value)
}

fn parallel(
    checker: &mut Checker<'_>,
    iteration: &ast::Loop,
) -> Result<Option<Expression>, Diagnostic> {
    iteration
        .parallel
        .as_ref()
        .map(|limit| {
            let value = infallible(checker, limit, Some(&Type::Int))?;
            if !value.range.is_some_and(|range| {
                range.minimum >= numeric::Number::Int(1)
                    && range.maximum <= numeric::Number::Int(65536)
            }) {
                return Err(Diagnostic::new(
                    "C008",
                    "parallel loop capacity must be proved within 1..65536",
                    limit.span,
                ));
            }
            if iteration.sort
                || iteration.take
                || iteration
                    .rows
                    .iter()
                    .any(|row| !matches!(row.aggregate, Aggregate::List | Aggregate::Do))
            {
                return Err(Diagnostic::new(
                    "C005",
                    "parallel loop allows only list/do rows, without sort or take",
                    limit.span,
                ));
            }
            Ok(value)
        })
        .transpose()
}

fn sort_keys(checker: &mut Checker<'_>, row: &ast::LoopRow) -> Result<Vec<SortKey>, Diagnostic> {
    let mut sort = Vec::new();
    if let Some(keys) = &row.sort {
        if row.aggregate != Aggregate::List {
            return Err(Diagnostic::new(
                "C005",
                "sort is only allowed on list rows",
                keys.span,
            ));
        }
        let ast::ExpressionKind::List(keys) = &keys.kind else {
            return Err(Diagnostic::new(
                "C005",
                "sort requires a list of asc or desc keys",
                keys.span,
            ));
        };
        if keys.is_empty() {
            return Err(Diagnostic::new(
                "C005",
                "sort requires at least one key",
                row.span,
            ));
        }
        for key in keys {
            let ast::ExpressionKind::Field(source, direction) = &key.kind else {
                return Err(Diagnostic::new(
                    "C005",
                    "sort key requires .asc or .desc",
                    key.span,
                ));
            };
            if direction != "asc" && direction != "desc" {
                return Err(Diagnostic::new(
                    "C005",
                    "sort key requires .asc or .desc",
                    key.span,
                ));
            }
            let value = infallible(checker, source, None)?;
            if !total_order(&value.value_type) {
                return Err(Diagnostic::new(
                    "C005",
                    "sort key requires a non-null total order",
                    source.span,
                ));
            }
            sort.push(SortKey {
                value,
                descending: direction == "desc",
            });
        }
    }
    Ok(sort)
}

fn aggregate_type<'a>(
    row: &ast::LoopRow,
    output_type: Option<&'a Type>,
    item_kind: &Type,
) -> Result<Option<&'a Type>, Diagnostic> {
    Ok(match (row.aggregate, output_type) {
        (Aggregate::Fold | Aggregate::FoldUntil, Some(_)) => None,
        (Aggregate::List, Some(Type::List(inner))) => Some(inner.as_ref()),
        (Aggregate::Group, Some(Type::Map(key, values))) if matches!(values.as_ref(), Type::List(inner) if **inner == *item_kind) => {
            Some(key.as_ref())
        }
        (Aggregate::Index, Some(Type::Map(key, value))) if **value == *item_kind => {
            Some(key.as_ref())
        }
        (Aggregate::Sum, Some(kind @ (Type::Int | Type::Float | Type::Decimal))) => Some(kind),
        (Aggregate::Count, Some(Type::Int)) => None,
        (Aggregate::First, Some(Type::Optional(inner))) => Some(inner.as_ref()),
        (Aggregate::Min | Aggregate::Max, Some(Type::Optional(inner))) if total_order(inner) => {
            Some(inner.as_ref())
        }
        (Aggregate::Any | Aggregate::All, Some(Type::Bool)) => Some(&Type::Bool),
        (Aggregate::Do, None | Some(Type::Int)) => None,
        _ => {
            return Err(Diagnostic::new(
                "C005",
                "loop aggregate does not match its output type",
                row.span,
            ));
        }
    })
}

fn take_limit(
    checker: &mut Checker<'_>,
    row: &ast::LoopRow,
) -> Result<Option<Expression>, Diagnostic> {
    row.take
        .as_ref()
        .map(|limit| {
            if row.aggregate != Aggregate::List {
                return Err(Diagnostic::new(
                    "C005",
                    "take is only allowed on list rows",
                    limit.span,
                ));
            }
            let value = infallible(checker, limit, Some(&Type::Int))?;
            if !value
                .range
                .is_some_and(|range| range.minimum >= numeric::Number::Int(0))
            {
                return Err(Diagnostic::new(
                    "C008",
                    "take requires a proved nonnegative Int",
                    limit.span,
                ));
            }
            Ok(value)
        })
        .transpose()
}

fn total_order(kind: &Type) -> bool {
    matches!(
        kind,
        Type::Int
            | Type::Decimal
            | Type::Text
            | Type::Bool
            | Type::ModelId(_)
            | Type::DateTime
            | Type::Date
            | Type::Time
            | Type::Duration
    )
}
