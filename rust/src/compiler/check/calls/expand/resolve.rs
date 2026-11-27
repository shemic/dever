//! 具名参数只在静态调用位置使用；作用域绑定不改写源码名字或全局来源索引。

use super::*;
use crate::syntax::ast::{Body, Expression, ExpressionKind, Statement};

impl<'a> Expander<'a, '_> {
    pub(super) fn body(
        &mut self,
        caller: usize,
        function: &'a ast::Function,
    ) -> Result<(), Diagnostic> {
        let inputs = function
            .inputs
            .iter()
            .chain(&function.outputs)
            .map(|field| field.name.as_str())
            .collect::<HashSet<_>>();
        match &function.body {
            Body::Loop(iteration) => self.loop_calls(caller, iteration, inputs)?,
            Body::Statements(statements) => {
                let mut locals = inputs;
                for statement in statements {
                    self.statement(caller, statement, &mut locals)?;
                }
            }
            Body::Flow(steps) => {
                let mut locals = inputs;
                for step in steps {
                    self.statement(caller, &step.statement, &mut locals)?;
                }
            }
            Body::Rule(rule) => self.rule_calls(caller, rule, &inputs)?,
            Body::Contract | Body::Command { .. } | Body::Worker { .. } => {}
        }
        Ok(())
    }

    fn rule_calls(
        &mut self,
        caller: usize,
        rule: &'a ast::Rule,
        inputs: &HashSet<&'a str>,
    ) -> Result<(), Diagnostic> {
        for row in &rule.rows {
            let mut locals = inputs.clone();
            for condition in &row.conditions {
                for pattern in &condition.alternatives {
                    if let ast::Pattern::Variant(_, bindings) = pattern {
                        locals.extend(bindings.iter().map(String::as_str));
                    }
                }
            }
            for value in row.results.iter().flatten() {
                self.expression(caller, value, &locals)?;
            }
        }
        Ok(())
    }

    fn statement(
        &mut self,
        caller: usize,
        statement: &'a Statement,
        locals: &mut HashSet<&'a str>,
    ) -> Result<(), Diagnostic> {
        match statement {
            Statement::Assign { target, value, .. } => {
                if let ExpressionKind::Name(name) = &target.kind
                    && self.bindings[caller].contains_key(name)
                {
                    return Err(Diagnostic::new(
                        "C005",
                        "handler input parameters are read-only",
                        target.span,
                    ));
                }
                self.expression(caller, value, locals)?;
                self.expression(caller, target, locals)?;
                if let ExpressionKind::Name(name) = &target.kind {
                    locals.insert(name);
                }
            }
            Statement::Check {
                condition, error, ..
            } => {
                self.expression(caller, condition, locals)?;
                self.expression(caller, error, locals)?;
            }
            Statement::Action(value) => self.expression(caller, value, locals)?,
        }
        Ok(())
    }

    fn loop_calls(
        &mut self,
        caller: usize,
        iteration: &'a ast::Loop,
        inputs: HashSet<&'a str>,
    ) -> Result<(), Diagnostic> {
        if let ExpressionKind::Call(target, arguments) = &iteration.source.kind
            && target.path().as_deref() == Some("walk")
            && !self
                .names
                .contains_key(&self.modules[target.span.source].reference("walk"))
            && !self.bindings[caller].contains_key("walk")
        {
            let [seed, next] = arguments.as_slice() else {
                return Err(Diagnostic::new(
                    "C005",
                    "walk requires a seed and named next function",
                    iteration.source.span,
                ));
            };
            self.expression(caller, seed, &inputs)?;
            let target = self.named(caller, next, &inputs)?;
            self.access(next.span.source, target, next.span)?;
            let through_handler = next
                .path()
                .is_some_and(|name| self.bindings[caller].contains_key(&name));
            self.edge(
                caller,
                target,
                iteration.source.span,
                next.span,
                through_handler,
                Vec::new(),
            );
            self.graph.walks.insert((caller, iteration.source.span));
        } else {
            self.expression(caller, &iteration.source, &inputs)?;
        }
        if let Some(limit) = &iteration.parallel {
            self.expression(caller, limit, &inputs)?;
        }
        for row in &iteration.rows {
            for value in row
                .take
                .iter()
                .chain(row.fold.iter().map(|fold| &fold.seed))
            {
                self.expression(caller, value, &inputs)?;
            }
        }
        let mut locals = inputs;
        locals.insert(&iteration.item);
        for filter in &iteration.filters {
            self.expression(caller, filter, &locals)?;
        }
        for row in &iteration.rows {
            let mut locals = locals.clone();
            for pattern in row
                .conditions
                .iter()
                .flat_map(|condition| &condition.alternatives)
            {
                if let ast::Pattern::Variant(_, bindings) = pattern {
                    locals.extend(bindings.iter().map(String::as_str));
                }
            }
            if let Some((guard, _)) = &row.guard {
                self.expression(caller, guard, &locals)?;
            }
            if let Some(sort) = &row.sort {
                self.expression(caller, sort, &locals)?;
            }
            if let Some(value) = &row.value {
                if let Some(fold) = &row.fold {
                    locals.insert(&fold.accumulator);
                }
                self.expression(caller, value, &locals)?;
            }
        }
        Ok(())
    }
    fn expression(
        &mut self,
        caller: usize,
        root: &'a Expression,
        locals: &HashSet<&'a str>,
    ) -> Result<(), Diagnostic> {
        let mut pending = vec![root];
        while let Some(expression) = pending.pop() {
            match &expression.kind {
                ExpressionKind::Rule(rule) => self.rule_calls(caller, rule, locals)?,
                ExpressionKind::Loop(l) => self.loop_calls(caller, l, locals.clone())?,
                ExpressionKind::Call(target, arguments) => {
                    let static_arguments =
                        self.call(caller, expression, target, arguments, locals)?;
                    pending.extend(arguments.iter().enumerate().filter_map(|(index, value)| {
                        (!static_arguments.contains(&index)).then_some(value)
                    }));
                }
                ExpressionKind::Field(value, _)
                | ExpressionKind::Unary(_, value)
                | ExpressionKind::Channel(_, value) => pending.push(value),
                ExpressionKind::Binary(_, left, right) => {
                    pending.extend([left.as_ref(), right.as_ref()])
                }
                ExpressionKind::List(values) => pending.extend(values),
                ExpressionKind::Map(values) => {
                    for (key, value) in values {
                        pending.extend([key, value]);
                    }
                }
                ExpressionKind::Record(_, values) => {
                    pending.extend(values.iter().map(|(_, value)| value))
                }
                ExpressionKind::Name(name) if self.bindings[caller].contains_key(name) => {
                    return Err(Diagnostic::new(
                        "C005",
                        "handler parameters can only be called or forwarded as static arguments",
                        expression.span,
                    ));
                }
                ExpressionKind::Literal(_) | ExpressionKind::Name(_) => {}
            }
        }
        Ok(())
    }

    fn call(
        &mut self,
        caller: usize,
        expression: &'a Expression,
        target: &'a Expression,
        arguments: &'a [Expression],
        locals: &HashSet<&str>,
    ) -> Result<Vec<usize>, Diagnostic> {
        let Some(name) = target.path() else {
            return Ok(Vec::new());
        };
        let bound = self.bindings[caller].get(&name).copied();
        let (target_index, static_arguments) = if let Some(target) = bound {
            (target, Vec::new())
        } else {
            let module = &self.modules[expression.span.source];
            let Some(&template) = self.names.get(&module.reference(&name)) else {
                if matches!(
                    name.as_str(),
                    "dever.system.httpServe"
                        | "dever.system.httpServeTls"
                        | "dever.system.httpServeLive"
                        | "dever.system.httpServeLiveTls"
                ) && let Some(route) = arguments.first()
                {
                    let target = self.named(caller, route, locals)?;
                    let bound = route
                        .path()
                        .is_some_and(|name| self.bindings[caller].contains_key(&name));
                    self.edge(caller, target, route.span, route.span, bound, Vec::new());
                    return Ok(vec![0]);
                }
                if name == "timeout"
                    && let [_, _, fallback] = arguments
                {
                    let target = self.named(caller, fallback, locals)?;
                    let bound = fallback
                        .path()
                        .is_some_and(|name| self.bindings[caller].contains_key(&name));
                    self.edge(
                        caller,
                        target,
                        fallback.span,
                        fallback.span,
                        bound,
                        Vec::new(),
                    );
                    return Ok(vec![2]);
                }
                // 内建调用和构造器由表达式类型检查解析，不伪造函数边。
                return Ok(Vec::new());
            };
            self.application(caller, template, arguments, locals, expression.span)?
        };
        self.access(expression.span.source, target_index, expression.span)?;
        self.edge(
            caller,
            target_index,
            expression.span,
            target.span,
            bound.is_some(),
            static_arguments.clone(),
        );
        Ok(static_arguments)
    }

    pub(super) fn edge(
        &mut self,
        caller: usize,
        target: usize,
        span: Span,
        site: Span,
        through_handler: bool,
        static_arguments: Vec<usize>,
    ) {
        let edge = self.graph.edges.len();
        self.graph.outgoing[caller].push(edge);
        self.graph.incoming[target].push(edge);
        self.graph.by_span.insert((caller, span), edge);
        self.graph.edges.push(Call {
            caller,
            target,
            span,
            site,
            through_handler,
            static_arguments,
        });
    }

    fn application(
        &mut self,
        caller: usize,
        template: usize,
        arguments: &'a [Expression],
        locals: &HashSet<&str>,
        span: Span,
    ) -> Result<(usize, Vec<usize>), Diagnostic> {
        let source = self.templates[template];
        if source.inputs.len() != arguments.len() {
            return Err(Diagnostic::new(
                "C005",
                "function argument count differs",
                span,
            ));
        }
        let mut targets = Vec::new();
        let mut static_arguments = Vec::new();
        for (position, parameter) in source.inputs.iter().enumerate() {
            if parameter.kind.handler.is_none() {
                continue;
            }
            let argument = &arguments[position];
            let target = self.named(caller, argument, locals)?;
            targets.push(target);
            static_arguments.push(position);
            self.graph.contracts[caller].push(Contract {
                target,
                parameter,
                span: argument.span,
                forwarded: argument
                    .path()
                    .is_some_and(|name| self.bindings[caller].contains_key(&name)),
            });
        }
        Ok((self.instance(template, targets), static_arguments))
    }

    fn named(
        &mut self,
        caller: usize,
        value: &'a Expression,
        locals: &HashSet<&str>,
    ) -> Result<usize, Diagnostic> {
        let name = value.path().ok_or_else(|| {
            Diagnostic::new(
                "C005",
                "handler must be a statically named function or handler parameter",
                value.span,
            )
        })?;
        if let Some(&target) = self.bindings[caller].get(&name) {
            return Ok(target);
        }
        if locals.contains(name.as_str()) {
            return Err(Diagnostic::new(
                "C005",
                "runtime values cannot be handlers",
                value.span,
            ));
        }
        let module = &self.modules[value.span.source];
        let &template = self
            .names
            .get(&module.reference(&name))
            .ok_or_else(|| Diagnostic::new("C004", "unknown handler target", value.span))?;
        if self.templates[template]
            .inputs
            .iter()
            .any(|field| field.kind.handler.is_some())
        {
            return Err(Diagnostic::new(
                "C005",
                "a handler target cannot require unbound static parameters",
                value.span,
            ));
        }
        let target = self.instance(template, Vec::new());
        self.access(value.span.source, target, value.span)?;
        Ok(target)
    }

    fn access(&self, source: usize, target: usize, span: Span) -> Result<(), Diagnostic> {
        let target_source = self.graph.functions[target].span.source;
        let module = &self.modules[source];
        let target_module = &self.modules[self
            .graph
            .ports
            .get(&target)
            .map_or(target_source, |port| port.span.source)];
        if module.can_call(target_module)
            && (module.role != Role::Adapter
                || source == target_source
                || target_module.bundled_library())
        {
            return Ok(());
        }
        let mut error = Diagnostic::new(
            "C003",
            format!(
                "{} cannot call {}",
                module.identity(),
                self.graph.source_names[target]
            ),
            span,
        );
        error.related.push((
            self.graph.functions[target].span,
            "target definition".into(),
        ));
        Err(error)
    }
}
