//! Port 边界生成一次具体 codec；业务错误使用原 choice，协议故障保留来源和原因。
use super::*;
use crate::compiler::emit::AppendCode;

impl Writer<'_> {
    pub(super) fn worker(&mut self, operation: &Builtin, arguments: &[Expression], span: Span) {
        let Builtin::Worker {
            contract,
            entry,
            target,
            setting,
            ..
        } = operation
        else {
            unreachable!()
        };
        let function = &self.program.functions[*target];
        let signature = &function.signature;
        let fallible = !function.failures.is_empty();
        let output = types::output(function, self.program);
        let failure = if fallible {
            "Failure"
        } else {
            "std::convert::Infallible"
        };
        let manifest: serde_json::Value = serde_json::from_str(contract).unwrap();
        let source = &self.sources[span.source];
        let (line, column) = source.position(span.start);
        let location = format!("{}:{line}:{column}", source.path.display());
        self.put("{ use dever_runtime::wire::{self,serde}; ");
        let schema = manifest["schema"].as_str().unwrap();
        let image = crate::compiler::project::external::symbol(source, entry);
        self.output.text.append_code(format_args!("let fault = |error:String| -> ! {{ panic!(\"{{}}: Worker: {{}}\", {location:?}, error) }}; let image = {image}.prepare(task_scope).await.unwrap_or_else(|e|fault(e.to_string())); "));
        for (index, argument) in arguments.iter().enumerate() {
            crate::compiler::check::wire::collect(
                &argument.value_type,
                self.program,
                argument.span,
                &mut self.codecs.encoded,
            )
            .expect("checked Worker input");
            self.output
                .text
                .append_code(format_args!("let worker_arg{index} = "));
            self.expression(argument, false);
            self.put(";");
        }
        self.put("let payload=wire::json::Json::encode_with(|output|output.object(|output|{");
        for (index, field) in signature.inputs.iter().enumerate() {
            self.output.text.append_code(format_args!(
                "output.field({:?},{},|output|",
                field.name,
                index == 0
            ));
            application::json::value(
                &field.kind,
                &format!("&worker_arg{index}"),
                self.program,
                &mut self.output.text,
            );
            self.put(")?;");
        }
        self.put("Ok(())} )).unwrap_or_else(|e|fault(e));");
        self.output.text.append_code(format_args!(
            "let response=dever_runtime::worker::call(task_scope,&image,&CONTRACT_{schema},||{{"
        ));
        if let Some(setting) = setting {
            self.put("let value=");
            self.expression(
                &Expression {
                    kind: ExpressionKind::Setting(*setting),
                    value_type: self.program.settings[*setting].field.kind.clone(),
                    range: None,
                    known_bool: None,
                    span,
                },
                false,
            );
            self.put(";wire::json::Json::encode_with(|output|");
            setting_value(
                &self.program.settings[*setting].field.kind,
                "value",
                self.program,
                &mut self.output.text,
            );
            self.put(")");
        } else {
            self.put("Ok(wire::json::Json::compiled_literal(\"null\",1,0))");
        }
        self.output.text.append_code(format_args!(
            "}}, {:?},payload).await.unwrap_or_else(|e|fault(e.to_string()));",
            signature.source_name.rsplit('.').next().unwrap()
        ));
        record(
            "WorkerOutput",
            &signature.outputs,
            self.program,
            self.codecs,
            &mut self.output.text,
        );
        for failure in &function.failures {
            let Failure::Choice(index, variant) = failure else {
                unreachable!("Worker error choice")
            };
            let Shape::Choice(variants) = &self.program.definitions[*index].shape else {
                unreachable!()
            };
            record(
                &format!("WorkerError_{index}_{variant}"),
                &variants[*variant].fields,
                self.program,
                self.codecs,
                &mut self.output.text,
            );
        }
        self.output.text.append_code(format_args!("let decoded=(|| -> Result<Result<{output},{failure}>,String> {{ match &response.reply {{ dever_runtime::worker::Reply::Result(payload)=>{{let value:WorkerOutput=wire::serde_json::from_str(payload).map_err(|e|e.to_string())?;Ok(Ok("));
        match signature.outputs.len() {
            0 => self.put("()"),
            1 => self.put("value.f0"),
            n => {
                self.output.text.append_code(format_args!("{output}{{"));
                for i in 0..n {
                    self.output
                        .text
                        .append_code(format_args!("f{i}:value.f{i},"));
                }
                self.put("}");
            }
        }
        self.put(
            "))},dever_runtime::worker::Reply::Error{identity,payload}=>match identity.as_str(){",
        );
        for failure in &function.failures {
            let Failure::Choice(index, variant) = failure else {
                unreachable!()
            };
            let definition = &self.program.definitions[*index];
            let Shape::Choice(variants) = &definition.shape else {
                unreachable!()
            };
            let choice = &variants[*variant];
            self.output.text.append_code(format_args!("{:?}=>{{let value:WorkerError_{index}_{variant}=wire::serde_json::from_str(payload).map_err(|e|e.to_string())?;Ok(Err(Failure::{}({}",format!("{}.{}",definition.name,choice.name),symbol(&definition.name),types::variant(self.program,*index,*variant)));
            if !choice.fields.is_empty() {
                self.put("(");
                for i in 0..choice.fields.len() {
                    self.output.text.append_code(format_args!("value.f{i},"));
                }
                self.put(")");
            }
            self.put(")))},");
        }
        self.put("_=>Err(\"Worker returned an undeclared error identity\".into())}}})();let value=response.finish(decoded).await.unwrap_or_else(|e|fault(e));");
        self.put(if fallible {
            "value?}"
        } else {
            "value.unwrap_or_else(|never|match never{})}"
        });
    }
}

fn record(
    name: &str,
    fields: &[Field],
    program: &Program,
    codecs: &mut application::Codecs,
    text: &mut String,
) {
    text.append_code(format_args!("struct {name}{{\n"));
    for (index, field) in fields.iter().enumerate() {
        crate::compiler::check::wire::collect(
            &field.kind,
            program,
            field.span,
            &mut codecs.decoded,
        )
        .expect("checked Worker output");
        text.append_code(format_args!(
            "f{index}:{},\n",
            types::name(&field.kind, Storage::Owned, program)
        ));
    }
    text.push_str("}\n");
    application::wire::decode(name, fields, program, text);
}

fn setting_value(kind: &Type, source: &str, program: &Program, text: &mut String) {
    match kind {
        Type::Secret => text.append_code(format_args!(
            "output.value(dever_runtime::worker::setting_secret({source}))"
        )),
        Type::Optional(inner) => {
            text.append_code(format_args!("match ({source}).as_ref(){{Some(item)=>"));
            setting_value(inner, "item", program, text);
            text.push_str(",None=>output.value(&())}");
        }
        Type::List(inner) => {
            text.append_code(format_args!("output.array(|output|{{for (index,item) in ({source}).iter().enumerate(){{output.element(index==0,|output|"));
            setting_value(inner, "item", program, text);
            text.push_str(")?;}Ok(())})");
        }
        Type::Named(index) => {
            let Shape::Record(fields) = &program.definitions[*index].shape else {
                unreachable!("setting record")
            };
            text.push_str("output.object(|output|{");
            for (index, field) in fields.iter().enumerate() {
                text.append_code(format_args!(
                    "output.field({:?},{},|output|",
                    field.name,
                    index == 0
                ));
                setting_value(&field.kind, &format!("&({source}).f{index}"), program, text);
                text.push_str(")?;");
            }
            text.push_str("Ok(())})");
        }
        _ => text.append_code(format_args!("output.value({source})")),
    }
}

/// 同一 Adapter 的所有操作共用一份镜像与合同，不按操作重复准备 ELF。
pub(in crate::compiler::emit) fn declarations(program: &Program, text: &mut String) {
    let mut emitted = std::collections::BTreeSet::new();
    for function in &program.functions {
        let Body::Statements { statements, .. } = &function.body else {
            continue;
        };
        for statement in statements {
            let value = statement.value();
            let ExpressionKind::Builtin(Builtin::Worker { contract, .. }, _) = &value.kind else {
                continue;
            };
            let manifest: serde_json::Value = serde_json::from_str(contract).unwrap();
            let schema = manifest["schema"].as_str().unwrap();
            if !emitted.insert(schema.to_owned()) {
                continue;
            }
            text.append_code(format_args!("static CONTRACT_{schema}:dever_runtime::worker::Contract=dever_runtime::worker::Contract {{ port:{:?},schema:{schema:?},adapter:{:?},capabilities:&{:?},operations:&{:?} }};\n",manifest["port"].as_str().unwrap(),manifest["adapter"].as_str().unwrap(),manifest["capabilities"].as_array().unwrap().iter().map(|v|v.as_str().unwrap()).collect::<Vec<_>>(),manifest["operations"].as_array().unwrap().iter().map(|v|v.as_str().unwrap()).collect::<Vec<_>>()));
        }
    }
}
