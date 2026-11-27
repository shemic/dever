//! 在协议边界移动请求和响应字段，不生成业务 DTO 或重复类型检查。
use super::*;
use crate::compiler::emit::AppendCode;

impl Writer<'_> {
    pub(in crate::compiler::emit::operations) fn http_reply(
        &mut self,
        operation: StandardOp,
        values: &[Expression],
        output: &Type,
    ) {
        let method = match operation {
            StandardOp::HttpRespond => "respond",
            StandardOp::HttpStart => "start",
            StandardOp::HttpWrite => "write",
            StandardOp::HttpFinish => "finish",
            StandardOp::SseStart => "start_sse",
            StandardOp::SseSend => "send_event",
            _ => unreachable!(),
        };
        let Type::Named(result) = output else {
            unreachable!()
        };
        self.put("match (");
        self.expression(&values[0], false);
        self.output.text.append_code(format_args!(").{method}("));
        for (index, value) in values.iter().enumerate().skip(1) {
            if index > 1 {
                self.put(", ");
            }
            self.expression(value, true);
        }
        self.output.text.append_code(format_args!(
            ").await {{ Ok(()) => {}, Err(error) => {}(error.to_string()) }}",
            types::variant(self.program, *result, 0),
            types::variant(self.program, *result, 1)
        ));
    }

    pub(in crate::compiler::emit::operations) fn http_serve(
        &mut self,
        target: usize,
        tls: bool,
        live: bool,
        values: &[Expression],
        output: &Type,
    ) {
        let Type::Named(result) = output else {
            unreachable!()
        };
        let function = &self.program.functions[target];
        self.put("{ let listener = ");
        self.expression(&values[0], false);
        self.put("; let limits = ");
        self.expression(&values[1], false);
        self.put("; ");
        if function.adapter_setting.is_some() {
            self.put("let adapter_setting=std::sync::Arc::clone(adapter_setting);");
        }
        if function.uses_settings {
            self.put("let settings = std::sync::Arc::clone(settings); ");
        }
        if function.effects.database {
            self.put("let database=database.clone(); ");
        }
        if live {
            self.put(
                "match dever_runtime::http::serve_live(task_scope, move |request, reply, scope| { ",
            );
        } else {
            self.output.text.append_code(format_args!("match dever_runtime::http::serve::<{}, _, _>(task_scope, move |request, scope| {{ ", function.effects.scope()));
        }
        if function.adapter_setting.is_some() {
            self.put("let adapter_setting=std::sync::Arc::clone(&adapter_setting);");
        }
        if function.uses_settings {
            self.put("let settings = std::sync::Arc::clone(&settings); ");
        }
        if function.effects.database {
            self.put("let database=database.clone(); ");
        }
        self.put("async move { ");
        if function.effects.database {
            self.put("let mut db_context=dever_runtime::database::Context::default(); ");
        }
        self.output.text.append_code(format_args!(
            "let response = {}(",
            symbol(&function.signature.name)
        ));
        if function.test_trace {
            self.put("&mut None,");
        }
        if function.effects.scope() {
            self.put("&scope,");
        }
        if function.effects.database {
            self.put("&database, &mut db_context,");
        }
        if function.uses_settings {
            self.put("&settings,");
        }
        if function.adapter_setting.is_some() {
            self.put("&adapter_setting,");
        }
        if self.decisions[target].parameters[0] == Storage::Owned {
            self.put("request");
        } else {
            self.put("&request");
        }
        if live {
            self.put(if self.decisions[target].parameters[1] == Storage::Owned {
                ", reply"
            } else {
                ", &reply"
            });
        }
        self.put(")");
        if function.effects.suspends {
            self.put(".await");
        }
        if !function.failures.is_empty() {
            self.put(".map_err(|error| (match error {");
            types::failure_names(&function.failures, self.program, &mut self.output.text);
            self.put("_ => unreachable!(\"checked handler failure set\") }).to_owned())?");
        }
        self.put("; Ok(response) } }, listener, ");
        self.http_limits();
        if live {
            self.put(", &{");
            self.put("let live = ");
            self.expression(&values[2], false);
            self.put("; dever_runtime::http::LiveLimits { chunk_bytes: live.f0, idle_ms: live.f1, heartbeat_ms: live.f2 } }");
        }
        self.put(", ");
        if tls {
            self.put("Some(");
            self.expression(&values[if live { 3 } else { 2 }], false);
            self.put(")");
        } else {
            self.put("None");
        }
        self.output.text.append_code(format_args!(
            ").await {{ Ok(()) => {}, Err(error) => {}(error.to_string()) }} }}",
            types::variant(self.program, *result, 0),
            types::variant(self.program, *result, 1)
        ));
    }

    fn http_limits(&mut self) {
        self.put("&dever_runtime::http::Limits { header_bytes: limits.f0, body_bytes: limits.f1, timeout_ms: limits.f2, connections: limits.f3, http2: limits.f4.as_ref().map(|h2| dever_runtime::http::Http2Limits { streams: h2.f0, stream_window_bytes: h2.f1, connection_window_bytes: h2.f2 }) }");
    }

    pub(in crate::compiler::emit::operations) fn http_send(
        &mut self,
        operation: StandardOp,
        values: &[Expression],
        output: &Type,
    ) {
        let pooled = operation != StandardOp::HttpSend;
        let Type::Named(result) = output else {
            unreachable!()
        };
        let Shape::Choice(variants) = &self.program.definitions[*result].shape else {
            unreachable!()
        };
        let response = &variants[0].fields[0].kind;
        let Type::Named(response_index) = response else {
            unreachable!()
        };
        let Shape::Record(fields) = &self.program.definitions[*response_index].shape else {
            unreachable!()
        };
        let convert = if let Type::AsyncStream(item) = &fields[2].kind {
            let Type::Named(event) = item.as_ref() else {
                unreachable!()
            };
            Some((
                types::variant(self.program, *event, 0),
                types::variant(self.program, *event, 1),
            ))
        } else {
            None
        };
        let ready = types::variant(self.program, *result, 0);
        let failed = types::variant(self.program, *result, 1);
        self.put("{ ");
        if pooled {
            self.put("let client = ");
            self.expression(&values[0], false);
        } else {
            self.put("let address = ");
            self.expression(&values[0], false);
            self.put("; let port = ");
            self.expression(&values[1], false);
            self.put("; let limits = ");
            self.expression(&values[3], false);
        }
        self.put("; let request = ");
        self.expression(&values[if pooled { 1 } else { 2 }], true);
        self.put(if operation == StandardOp::HttpOpenStream {
            "; match client.open_stream("
        } else if operation == StandardOp::HttpOpen {
            "; match client.open("
        } else if pooled {
            "; match client.request("
        } else {
            "; match dever_runtime::http::send(address, port, "
        });
        self.put("request");
        if operation == StandardOp::HttpOpenStream {
            let Type::Named(request) = values[1].value_type else {
                unreachable!()
            };
            let Shape::Record(fields) = &self.program.definitions[request].shape else {
                unreachable!()
            };
            let Type::AsyncStream(event) = &fields[3].kind else {
                unreachable!()
            };
            let Type::Named(event) = event.as_ref() else {
                unreachable!()
            };
            let chunk = types::variant(self.program, *event, 0);
            let failed = types::variant(self.program, *event, 1);
            self.output.text.append_code(format_args!(", |event| match event {{ {chunk}(bytes) => Ok(bytes), {failed}(message) => Err(std::io::Error::other(message)) }}"));
        }
        if let Some((ready, failed)) = convert {
            self.output.text.append_code(format_args!(", |result| match result {{ Ok(bytes) => {ready}(bytes), Err(error) => {failed}(error.to_string()) }}"));
        }
        if !pooled {
            self.put(", ");
            self.http_limits();
        }
        self.put(").await {");
        self.output.text.append_code(format_args!(
            "Ok(response) => {ready}(response), Err(error) => {failed}(error.to_string()) }} }}"
        ));
    }

    pub(in crate::compiler::emit::operations) fn http_client(
        &mut self,
        close: bool,
        values: &[Expression],
        output: &Type,
    ) {
        let Type::Named(result) = output else {
            unreachable!()
        };
        let ready = types::variant(self.program, *result, 0);
        let failed = types::variant(self.program, *result, 1);
        self.put("{ ");
        if close {
            self.put("match (");
            self.expression(&values[0], false);
            self.put(").close().await");
        } else {
            for (name, value) in ["origin", "tls", "limits", "pool"].into_iter().zip(values) {
                self.output.text.append_code(format_args!("let {name} = "));
                self.expression(value, false);
                self.put("; ");
            }
            self.put("match dever_runtime::http::client(origin, tls, ");
            self.http_limits();
            self.put(", &dever_runtime::http::PoolLimits { idle_ms: pool.f0, chunk_bytes: pool.f1, read_ms: pool.f2 }, task_scope).await");
        }
        let success = if close {
            format!("Ok(()) => {ready}")
        } else {
            format!("Ok(client) => {ready}(client)")
        };
        self.output.text.append_code(format_args!(
            " {{ {success}, Err(error) => {failed}(error.to_string()) }} }}"
        ));
    }
}
