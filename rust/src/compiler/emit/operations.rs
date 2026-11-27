//! 数值故障携带原位置，集合只执行对应的成熟库操作。

pub(super) mod auth;
mod bytes;
mod calendar;
mod clock;
pub(super) mod database;
mod io;
mod json;
mod process;
mod resource;
mod standard;
mod task;
mod testing;
pub(super) mod worker;

use super::*;
use crate::compiler::emit::AppendCode;

impl Writer<'_> {
    pub(super) fn binary(
        &mut self,
        operation: Binary,
        left: &Expression,
        right: &Expression,
        span: Span,
    ) {
        if matches!(operation, Binary::Equal | Binary::NotEqual)
            && (matches!(left.kind, ExpressionKind::Null)
                || matches!(right.kind, ExpressionKind::Null))
            && (!self.program.comparable(&left.value_type)
                || !self.program.comparable(&right.value_type))
        {
            let value = if matches!(left.kind, ExpressionKind::Null) {
                right
            } else {
                left
            };
            self.put("(");
            self.expression(value, false);
            self.put(if operation == Binary::Equal {
                ").is_none()"
            } else {
                ").is_some()"
            });
            return;
        }
        let numeric = match operation {
            Binary::Add => Some("add"),
            Binary::Subtract => Some("sub"),
            Binary::Multiply => Some("mul"),
            Binary::Divide | Binary::Quotient => Some("div"),
            Binary::Remainder => Some("rem"),
            _ => None,
        };
        if let Some(method) = numeric {
            match left.value_type {
                Type::Int => {
                    self.output.text.append_code(format_args!("int::{method}("));
                    self.expression(left, false);
                    self.put(", ");
                    self.expression(right, false);
                    self.put(", ");
                    self.fault_info(span, "arithmetic fault");
                    self.put(")");
                    return;
                }
                Type::Decimal => {
                    self.decimal = true;
                    self.put("checked_number((");
                    self.expression(left, false);
                    self.output
                        .text
                        .append_code(format_args!(").checked_{method}("));
                    self.expression(right, false);
                    self.put(", &mut decimal_context), ");
                    self.fault_info(span, "arithmetic fault");
                    self.put(")");
                    return;
                }
                _ => {}
            }
        }
        if operation == Binary::Add && left.value_type == Type::Text {
            let text = self.temp();
            let suffix = self.temp();
            self.output
                .text
                .append_code(format_args!("{{ let mut {text} = "));
            self.expression(left, true);
            self.output
                .text
                .append_code(format_args!("; let {suffix}: &str = "));
            self.expression(right, false);
            self.output
                .text
                .append_code(format_args!("; {text}.push_str({suffix}); {text} }}"));
            return;
        }
        let token = match operation {
            Binary::Add => "+",
            Binary::Subtract => "-",
            Binary::Multiply => "*",
            Binary::Divide => "/",
            Binary::Equal => "==",
            Binary::NotEqual => "!=",
            Binary::Less => "<",
            Binary::LessEqual => "<=",
            Binary::Greater => ">",
            Binary::GreaterEqual => ">=",
            Binary::And => "&&",
            Binary::Or => "||",
            _ => unreachable!("checked operator"),
        };
        self.put("(");
        self.expression(left, false);
        self.put(token);
        self.expression(right, false);
        self.put(")");
    }

    pub(super) fn builtin(
        &mut self,
        operation: Builtin,
        values: &[Expression],
        owned: bool,
        output: &Type,
        span: Span,
    ) {
        match operation {
            worker @ Builtin::Worker { .. } => self.worker(&worker, values, span),
            command @ Builtin::Command { .. } => self.command(&command, values, output, span),
            Builtin::Test(operation) => self.test_operation(operation,values,span),
            Builtin::Request(operation) => self.request(operation,values),
            Builtin::Session(operation) => self.session(operation, values),
            Builtin::Authorization(operation) => self.authorization(operation, values, output),
            Builtin::Identity(operation) => match operation {
                IdentityOp::Id => self.put("identity.id().to_owned()"),
                IdentityOp::Session => self.put("identity.claims().session.clone()"),
                IdentityOp::User(source) | IdentityOp::Tenant(source) => {
                    let method = if matches!(operation, IdentityOp::User(_)) { "user" } else { "tenant" };
                    self.output.text.append_code(format_args!("identity.{method}().map(dever_runtime::database::Id::<{source}>)"));
                }
            },
            Builtin::JobStates { system, .. } => self.job_states(values,system,true),
            Builtin::Enqueue {job,mode,..} => self.enqueue(job,mode,values,true),
            Builtin::ModelNow => self.put("dever_runtime::value::calendar::DateTime::now().map_err(|message|dever_runtime::database::Error::new(dever_runtime::database::Kind::InvalidData,message))?"),
            Builtin::ModelUuid => self.put("dever_runtime::value::uuid::Uuid::from(dever_runtime::database::scalar::generated_uuid()?)"),
            Builtin::ModelInput { .. } => unreachable!("Model input emitted at database boundary"),
            Builtin::Database { record, error, operation, relations } => self.database(record, error, operation, &relations, values, true),
            Builtin::Channel(operation) => self.channel(operation, values, output, span),
            Builtin::Stream(operation) => self.stream(operation, values, span),
            Builtin::Task(operation) => self.task(operation, values, span, true),
            Builtin::Clock(operation) => self.clock(operation, values, output),
            Builtin::Calendar(operation) => self.calendar(operation, values, output),
            Builtin::Standard(operation) => self.standard(operation, values, output, span),
            Builtin::Json(operation) => self.json(operation, values, output),
            Builtin::BytesFromText
            | Builtin::BytesToText
            | Builtin::BytesFromBase64
            | Builtin::BytesFromInts
            | Builtin::BytesAt
            | Builtin::BytesSlice
            | Builtin::BytesConcat => self.bytes(operation, values, output),
            Builtin::Entries => {
                self.put("(");
                self.expression(&values[0], true);
                self.put(").into_entries()");
            }
            Builtin::Contains => {
                let collection = self.temp();
                let target = self.temp();
                let item = self.temp();
                self.output.text.append_code(format_args!("{{ let {collection} = "));
                self.expression(&values[0], false);
                self.output.text.append_code(format_args!("; let {target} = "));
                self.expression(&values[1], false);
                self.output.text.append_code(format_args!("; {collection}.iter().any(|{item}| "));
                let Type::List(element) = &values[0].value_type else {
                    unreachable!()
                };
                self.borrowed_value(&format!("(*{item})"), element, Storage::Owned);
                self.output.text.append_code(format_args!(" == {target}) }}"));
            }
            Builtin::Length => {
                self.put("(");
                self.expression(&values[0], false);
                self.put(if values[0].value_type == Type::Text {
                    ").chars().count() as i64"
                } else {
                    ").len() as i64"
                });
            }
            Builtin::Append => {
                let list = self.temp();
                let item = self.temp();
                let receiver_last = operation.receiver_last(values);
                self.put("{ ");
                if !receiver_last {
                    self.output.text.append_code(format_args!("let mut {list} = "));
                    self.expression(&values[0], true);
                    self.put("; ");
                }
                self.output.text.append_code(format_args!("let {item} = "));
                self.expression(&values[1], true);
                if receiver_last {
                    self.output.text.append_code(format_args!("; let mut {list} = "));
                    self.expression(&values[0], true);
                }
                self.output.text.append_code(format_args!("; {list}.push({item}); {list} }}"));
            }
            Builtin::Put | Builtin::Remove => {
                let map = self.temp();
                let key = self.temp();
                let receiver_last = operation.receiver_last(values);
                self.put("{ ");
                if !receiver_last {
                    self.output.text.append_code(format_args!("let mut {map} = "));
                    self.expression(&values[0], true);
                    self.put("; ");
                }
                self.output.text.append_code(format_args!("let {key} = "));
                self.expression(&values[1], operation == Builtin::Put);
                if operation == Builtin::Put {
                    let value = self.temp();
                    self.output.text.append_code(format_args!("; let {value} = "));
                    self.expression(&values[2], true);
                    if receiver_last {
                        self.output.text.append_code(format_args!("; let mut {map} = "));
                        self.expression(&values[0], true);
                    }
                    self.output.text.append_code(format_args!("; {map}.put({key}, {value});"));
                } else {
                    let reference = if values[1].value_type == Type::Text {
                        ""
                    } else {
                        "&"
                    };
                    self.output.text.append_code(format_args!("; {map}.remove({reference}{key});"));
                }
                self.output.text.append_code(format_args!(" {map} }}"));
            }
            Builtin::Get => {
                let collection = self.temp();
                let key = self.temp();
                self.output.text.append_code(format_args!("{{ let {collection} = "));
                self.expression(&values[0], false);
                self.output.text.append_code(format_args!("; let {key} = "));
                self.expression(&values[1], false);
                self.put("; ");
                let element = match &values[0].value_type {
                    Type::List(element) => element.as_ref(),
                    Type::Map(_, element) => element.as_ref(),
                    _ => unreachable!(),
                };
                match &values[0].value_type {
                    Type::List(_) => self.output.text.append_code(format_args!("usize::try_from({key}).ok().and_then(|index| {collection}.get(index))")),
                    Type::Map(key_type, _) => self.output.text.append_code(format_args!("{collection}.get({}{key})",
                        if **key_type == Type::Text { "" } else { "&" })),
                    _ => unreachable!(),
                }
                if let Type::Optional(inner) = element {
                    self.put(".and_then(|value| ");
                    if ownership::copy(inner, self.program) {
                        self.put("*value");
                    } else if owned {
                        self.put("value.clone()");
                    } else {
                        self.borrowed_value("value", element, Storage::Owned);
                    }
                    self.put(")");
                } else if ownership::copy(element, self.program) {
                    self.put(".copied()");
                } else if owned {
                    self.put(".cloned()");
                } else if matches!(element, Type::Text) {
                    self.put(".map(String::as_str)");
                } else if matches!(element, Type::List(_)) {
                    self.put(".map(Vec::as_slice)");
                }
                self.put(" }");
            }
        }
    }
}
