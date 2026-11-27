//! 外部 command 的固定 Port 合同由语法构造，开发者只声明目标和真实资源限额。
use super::*;
use crate::syntax::ast::*;

impl Parser {
    pub(super) fn external(&mut self) -> Result<Declaration, Diagnostic> {
        let start = self.expect("external")?;
        let (ecosystem, _) = self.name()?;
        if !matches!(
            ecosystem.as_str(),
            "exec" | "command" | "go" | "npm" | "pip"
        ) {
            return Err(self.error("external requires exec, command, go, npm or pip"));
        }
        let token = self.take();
        let Kind::Text(entry) = token.kind else {
            return Err(self.error("external command requires a quoted executable path"));
        };
        if entry.is_empty()
            || !std::path::Path::new(&entry)
                .components()
                .all(|part| matches!(part, std::path::Component::Normal(_)))
        {
            return Err(Diagnostic::new(
                "P001",
                "external command path must stay within its domain",
                token.span,
            ));
        }
        self.expect("{")?;
        self.lines();
        if ecosystem != "command" {
            let mut capabilities = Vec::new();
            let mut libraries: Vec<String> = Vec::new();
            let mut files = Vec::new();
            while !self.is("}") {
                if self.is("file") && matches!(ecosystem.as_str(), "go" | "npm" | "pip") {
                    self.take();
                    let token = self.take();
                    let Kind::Text(path) = token.kind else {
                        return Err(self.error("file requires a quoted relative filename"));
                    };
                    if path.is_empty()
                        || !std::path::Path::new(&path)
                            .components()
                            .all(|p| matches!(p, std::path::Component::Normal(_)))
                        || files.contains(&path)
                    {
                        return Err(Diagnostic::new(
                            "P001",
                            "file requires a unique path inside the entry directory",
                            token.span,
                        ));
                    }
                    files.push(path);
                    self.separator("}")?;
                    continue;
                }
                if self.is("lib") && matches!(ecosystem.as_str(), "go" | "npm" | "pip") {
                    self.take();
                    let token = self.take();
                    let Kind::Text(library) = token.kind else {
                        return Err(self.error("lib requires a quoted module@version"));
                    };
                    if !library.rsplit_once('@').is_some_and(|(name, version)| {
                        !name.is_empty()
                            && !version.is_empty()
                            && !libraries
                                .iter()
                                .any(|prior| prior.rsplit_once('@').unwrap().0 == name)
                    }) {
                        return Err(Diagnostic::new(
                            "P001",
                            "lib requires a unique module@version",
                            token.span,
                        ));
                    }
                    libraries.push(library);
                    self.separator("}")?;
                    continue;
                }
                self.expect("allow")?;
                let (name, span) = self.name()?;
                if !matches!(name.as_str(), "network" | "file" | "process" | "gpu")
                    || capabilities.contains(&name)
                {
                    return Err(Diagnostic::new(
                        "P001",
                        "unknown or repeated external capability",
                        span,
                    ));
                }
                capabilities.push(name);
                self.separator("}")?;
            }
            self.expect("}")?;
            self.line_end()?;
            capabilities.sort();
            libraries.sort();
            files.sort();
            return Ok(Declaration::External {
                ecosystem,
                entry,
                files,
                libraries,
                capabilities,
                span: start.through(self.previous()),
            });
        }
        let mut timeout_ms = None;
        let mut output_limit = None;
        while !self.is("}") {
            let (name, span) = self.name()?;
            self.expect("=")?;
            let value = self.take();
            let Kind::Number(value) = value.kind else {
                return Err(Diagnostic::new(
                    "P001",
                    "command limit requires an integer",
                    value.span,
                ));
            };
            let number = value
                .parse::<u64>()
                .map_err(|_| Diagnostic::new("P001", "command limit requires an integer", span))?;
            let (slot, maximum) = match name.as_str() {
                "timeout_ms" => (&mut timeout_ms, 3_600_000),
                "output_limit" => (&mut output_limit, 8_388_608),
                _ => return Err(Diagnostic::new("P001", "unknown command limit", span)),
            };
            if number == 0 || number > maximum || slot.replace(number).is_some() {
                return Err(Diagnostic::new(
                    "P001",
                    "command limit is duplicated or out of range",
                    span,
                ));
            }
            self.separator("}")?;
        }
        self.expect("}")?;
        self.line_end()?;
        let span = start.through(self.previous());
        let kind = |name: &str| TypeRef {
            parameters: Vec::new(),
            name: name.into(),
            handler: None,
            arguments: Vec::new(),
            nullable: false,
            bounds: Vec::new(),
            span,
        };
        let field = |name: &str, kind| Field {
            modifiers: Vec::new(),
            name: name.into(),
            kind,
            private: false,
            span,
        };
        let mut args = kind("List");
        args.arguments.push(kind("Text"));
        let mut stdin = kind("Bytes");
        stdin.nullable = true;
        Ok(Declaration::Function(Function {
            block: false,
            transaction: false,
            name: "port.execute".into(),
            inputs: vec![field("args", args), field("stdin", stdin)],
            outputs: vec![field("output", kind("dever.process.Output"))],
            recover: None,
            fails: None,
            body: Body::Command {
                entry,
                timeout_ms: timeout_ms.unwrap_or(30_000),
                output_limit: output_limit.unwrap_or(1_048_576) as usize,
            },
            span,
        }))
    }
}
