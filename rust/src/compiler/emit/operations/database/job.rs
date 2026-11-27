//! 载荷沿用 wire 编码，入队与业务 Model 写入共用 Context 和现有队列事务。
use super::*;
use crate::compiler::emit::AppendCode;

const ENCODE_ERROR: &str = ".map_err(|error|dever_runtime::database::Error::new(dever_runtime::database::Kind::InvalidData,error))?";

impl Writer<'_> {
    pub(in crate::compiler::emit) fn enqueue(
        &mut self,
        job: usize,
        mode: Enqueue,
        values: &[Expression],
        propagate: bool,
    ) {
        let definition = &self.program.jobs[job];
        let database = self
            .program
            .databases()
            .iter()
            .position(|name| *name == definition.database)
            .unwrap();
        self.put("{ ");
        let prepared = self.prepare_model(values);
        self.put("(async { ");
        let method = match mode {
            Enqueue::Many(fields) => {
                self.put("let input = ");
                self.expression(&values[0], false);
                self.put("; if input.is_empty() { return Ok(Vec::new()); }");
                self.job_now();
                self.put("let mut items = Vec::with_capacity(input.len()); for item in input {");
                if let Some((key, payload)) = fields {
                    let input = &definition.inputs[0];
                    self.put("let payload = ");
                    self.json_encode_value(&input.kind, input.span, &format!("&item.f{payload}"));
                    self.put(ENCODE_ERROR);
                    self.output.text.append_code(format_args!("; items.push(dever_runtime::job::Item {{payload:Some(payload),key:item.f{key},at:now}});"));
                } else {
                    self.put(
                        "items.push(dever_runtime::job::Item {payload:None,key:item,at:now});",
                    );
                }
                self.put("}");
                "enqueue_many"
            }
            Enqueue::Immediate | Enqueue::Scheduled => {
                let payload = if definition.inputs.is_empty() {
                    "None"
                } else {
                    self.put("let payload = ");
                    self.json_encode(&values[0]);
                    self.put(ENCODE_ERROR);
                    self.put(";");
                    "Some(payload)"
                };
                self.put("let key = ");
                self.expression(&values[definition.inputs.len()], false);
                self.put(";");
                self.job_now();
                self.put("let at = ");
                if mode == Enqueue::Scheduled {
                    self.expression(values.last().unwrap(), false);
                    self.put(".millis()");
                } else {
                    self.put("now");
                }
                self.output.text.append_code(format_args!("; let items = dever_runtime::job::Item {{payload:{payload},key:key.as_str(),at}};"));
                "enqueue"
            }
        };
        self.output.text.append_code(format_args!("let executor=db_context.on(task_scope,database.storage.model({database})?).await?; dever_runtime::job::{method}(executor,task_scope,dever_runtime::job::Submission {{target:{:?},schema:JOB_SCHEMA_{job},execution:&database.execution,policy:dever_runtime::job::Policy {{retries:{},timeout_ms:{}}},items}},now).await }}).await.map_err(database_failure)",definition.name,definition.retries,definition.timeout_ms));
        if propagate {
            self.put("?");
        }
        self.put(" }");
        for pointer in prepared {
            self.prepared.remove(&pointer);
        }
    }

    pub(in crate::compiler::emit) fn job_states(
        &mut self,
        values: &[Expression],
        system: bool,
        propagate: bool,
    ) {
        let database = self
            .program
            .databases()
            .iter()
            .position(|name| *name == "default")
            .unwrap();
        self.put("{ ");
        let prepared = self.prepare_model(values);
        self.put("(async { let ids = ");
        self.expression(&values[0], false);
        let owner = if system { "None" } else { "Some(identity)" };
        self.output.text.append_code(format_args!("; let executor=db_context.on(task_scope,database.storage.model({database})?).await?; dever_runtime::job::states(executor,task_scope,database.storage.tenant(),{owner},&ids).await }}).await.map_err(database_failure)"));
        if propagate {
            self.put("?");
        }
        self.put(" }");
        for pointer in prepared {
            self.prepared.remove(&pointer);
        }
    }

    fn job_now(&mut self) {
        self.put("let now = dever_runtime::value::calendar::DateTime::now().map_err(|error|dever_runtime::database::Error::new(dever_runtime::database::Kind::InvalidData,error))?.millis();");
    }
}
