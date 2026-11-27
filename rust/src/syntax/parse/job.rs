//! Job 只声明队列合同，业务仍绑定本领域 App。
use super::*;
use crate::syntax::ast;
impl Parser {
    pub(super) fn schedule(&mut self) -> Result<Declaration, Diagnostic> {
        let start = self.take().span;
        let name = self.name()?.0;
        self.expect("=")?;
        let Kind::Text(cron) = self.take().kind else {
            return Err(self.error("schedule requires a literal UTC cron"));
        };
        self.expect("=")?;
        let target = self.path()?.0;
        self.line_end()?;
        Ok(Declaration::Schedule {
            name,
            cron,
            target,
            span: start.through(self.previous()),
        })
    }

    pub(super) fn job(&mut self, long: bool) -> Result<Declaration, Diagnostic> {
        let start = self.take().span;
        let name = self.name()?.0;
        let inputs = self.fields()?;
        let mut policy = Vec::new();
        for option in ["retry", "timeout"] {
            self.expect(option)?;
            self.expect("(")?;
            let token = self.take();
            let Kind::Number(value) = token.kind else {
                return Err(self.error("Job policy requires an integer literal"));
            };
            policy.push(
                value
                    .replace('_', "")
                    .parse::<i64>()
                    .map_err(|_| self.error("invalid Job policy integer"))?,
            );
            self.expect(")")?;
        }
        self.expect("=")?;
        let target = self.path()?.0;
        self.line_end()?;
        Ok(Declaration::Job(ast::Job {
            name,
            inputs,
            target,
            retries: policy[0],
            timeout_ms: policy[1],
            long,
            span: start.through(self.previous()),
        }))
    }
}
