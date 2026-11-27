//! 名义 ID 来自调用位置的声明合同；Provider 配置必须与该身份类型一致。
use super::*;
impl Checker<'_> {
    pub(super) fn request(
        &mut self,
        name: &str,
        arguments: &[ast::Expression],
        span: Span,
    ) -> Result<Option<Expression>, Diagnostic> {
        let operation = match name {
            "dever.site.key" => RequestOp::Site,
            "dever.api.request.requestId" => RequestOp::RequestId,
            "dever.api.request.method" => RequestOp::Method,
            "dever.api.request.path" => RequestOp::Path,
            "dever.api.request.clientAddress" => RequestOp::ClientAddress,
            "dever.api.request.header" => RequestOp::Header,
            "dever.api.request.setHeader" => RequestOp::SetHeader,
            "dever.api.cookie" => RequestOp::Cookie,
            "dever.api.secretCookie" => RequestOp::SecretCookie,
            "dever.api.setCookie" => RequestOp::SetCookie,
            "dever.api.setSecretCookie" => RequestOp::SetSecretCookie,
            _ => return Ok(None),
        };
        let count = match operation {
            RequestOp::Header | RequestOp::Cookie | RequestOp::SecretCookie => 1,
            RequestOp::SetHeader => 2,
            RequestOp::SetCookie | RequestOp::SetSecretCookie => 3,
            _ => 0,
        };
        if arguments.len() != count {
            return Err(Diagnostic::new(
                "C005",
                "request operation argument count differs",
                span,
            ));
        }
        let values = arguments
            .iter()
            .enumerate()
            .map(|(index, v)| {
                let kind = match index {
                    1 if operation == RequestOp::SetSecretCookie => Type::Secret,
                    2 => Type::Named(
                        self.types
                            .named("dever.api.CookieOptions", span.source)
                            .expect("bundled CookieOptions"),
                    ),
                    _ => Type::Text,
                };
                self.expression(v, Some(&kind))
            })
            .collect::<Result<Vec<_>, _>>()?;
        if count > 0 {
            self.failures.extend([
                Failure::Api(ApiError::Invalid),
                Failure::Api(ApiError::Forbidden),
            ]);
        }
        let kind = match operation {
            RequestOp::Header | RequestOp::Cookie => Type::Optional(Box::new(Type::Text)),
            RequestOp::SecretCookie => Type::Optional(Box::new(Type::Secret)),
            RequestOp::SetHeader | RequestOp::SetCookie | RequestOp::SetSecretCookie => Type::Unit,
            _ => Type::Text,
        };
        Ok(Some(Self::node(
            ExpressionKind::Builtin(Builtin::Request(operation), values),
            kind,
            span,
        )))
    }

    pub(super) fn session(
        &mut self,
        name: &str,
        arguments: &[ast::Expression],
        span: Span,
    ) -> Result<Option<Expression>, Diagnostic> {
        let operation = match name {
            "dever.auth.issue" => SessionOp::Issue,
            "dever.auth.issueCookie" => SessionOp::IssueCookie,
            "dever.auth.clearCookie" => SessionOp::ClearCookie,
            _ => return Ok(None),
        };
        let inputs = if operation == SessionOp::ClearCookie {
            vec![]
        } else {
            vec![Type::Text, Type::Text, Type::Optional(Box::new(Type::Text))]
        };
        if arguments.len() != inputs.len() {
            return Err(Diagnostic::new(
                "C005",
                "session argument count differs",
                span,
            ));
        }
        let values = arguments
            .iter()
            .zip(inputs)
            .map(|(value, kind)| self.expression(value, Some(&kind)))
            .collect::<Result<Vec<_>, _>>()?;
        self.authorization_failures(span);
        let kind = if operation == SessionOp::Issue {
            Type::Secret
        } else {
            Type::Unit
        };
        Ok(Some(Self::node(
            ExpressionKind::Builtin(Builtin::Session(operation), values),
            kind,
            span,
        )))
    }

    fn authorization_failures(&mut self, span: Span) {
        self.failures.extend(
            [
                ApiError::Invalid,
                ApiError::Unauthorized,
                ApiError::Forbidden,
                ApiError::NotFound,
                ApiError::Conflict,
            ]
            .map(Failure::Api),
        );
        let error = self
            .types
            .named("dever.database.Error", span.source)
            .expect("authorization database errors");
        self.failures
            .extend((0..10).map(|variant| Failure::Choice(error, variant)));
    }

    pub(super) fn authorization(
        &mut self,
        name: &str,
        arguments: &[ast::Expression],
        span: Span,
    ) -> Result<Option<Expression>, Diagnostic> {
        use AuthOp::*;
        use Type::{Bool, Int, List, Named, Optional, Text, Unit, Uuid};
        let named = |name| {
            Named(
                self.types
                    .named(name, span.source)
                    .expect("bundled authorization type"),
            )
        };
        let (operation, inputs, kind) = match name {
            "dever.auth.permissions" => (
                Permissions,
                vec![],
                List(Box::new(named("dever.auth.Permission"))),
            ),
            "dever.auth.currentPermissions" => (
                CurrentPermissions,
                vec![],
                List(Box::new(named("dever.auth.Permission"))),
            ),
            "dever.auth.roles" => (Roles, vec![], List(Box::new(named("dever.auth.Role")))),
            "dever.auth.role" => (
                Role,
                vec![Text],
                Optional(Box::new(named("dever.auth.Role"))),
            ),
            "dever.auth.userRoles" => (
                UserRoles,
                vec![Int],
                List(Box::new(named("dever.auth.Role"))),
            ),
            "dever.auth.hasProtectedRoles" | "dever.auth.isOwner" => {
                (HasProtectedRoles, vec![Int], Bool)
            }
            "dever.auth.saveRole" => (SaveRole, vec![Text, Text, Bool, List(Box::new(Text))], Unit),
            "dever.auth.grantRole" => (GrantRole, vec![Int, Text], Unit),
            "dever.auth.revokeRole" => (RevokeRole, vec![Int, Text], Unit),
            "dever.auth.disableRole" => (DisableRole, vec![Text], Unit),
            "dever.auth.deleteRole" => (DeleteRole, vec![Text], Unit),
            "dever.auth.registerCapability" => (RegisterCapability, vec![Uuid], Text),
            "dever.auth.removeCapability" => (RemoveCapability, vec![Uuid], Unit),
            _ => return Ok(None),
        };
        if arguments.len() != inputs.len() {
            return Err(Diagnostic::new(
                "C005",
                "authorization argument count differs",
                span,
            ));
        }
        let values = arguments
            .iter()
            .zip(inputs)
            .enumerate()
            .map(|(index, (value, kind))| {
                if index == 0 && operation.user_argument() {
                    let checked = self.expression(value, None)?;
                    if !matches!(checked.value_type, Type::Int | Type::ModelId(_)) {
                        return Err(Diagnostic::new(
                            "C005",
                            "user reference must be Int or a nominal Model ID",
                            value.span,
                        ));
                    }
                    Ok(checked)
                } else {
                    self.expression(value, Some(&kind))
                }
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.authorization_failures(span);
        Ok(Some(Self::node(
            ExpressionKind::Builtin(Builtin::Authorization(operation), values),
            kind,
            span,
        )))
    }

    pub(super) fn identity(
        &self,
        name: &str,
        arguments: &[ast::Expression],
        expected: Option<&Type>,
        span: Span,
    ) -> Result<Option<Expression>, Diagnostic> {
        let operation = match name {
            "dever.auth.id" => IdentityOp::Id,
            "dever.auth.session" => IdentityOp::Session,
            "dever.auth.userId" | "dever.auth.tenantId" => {
                let Some(Type::Optional(inner)) = expected else {
                    return Err(Diagnostic::new(
                        "C005",
                        "identity ID requires a declared optional Model ID",
                        span,
                    ));
                };
                let Type::ModelId(source) = inner.as_ref() else {
                    return Err(Diagnostic::new(
                        "C005",
                        "identity ID must use a nominal Model ID",
                        span,
                    ));
                };
                if name == "dever.auth.userId" {
                    IdentityOp::User(*source)
                } else {
                    IdentityOp::Tenant(*source)
                }
            }
            _ => return Ok(None),
        };
        if !arguments.is_empty() {
            return Err(Diagnostic::new(
                "C005",
                "identity reads take no arguments",
                span,
            ));
        }
        let kind = match operation {
            IdentityOp::Id | IdentityOp::Session => Type::Text,
            IdentityOp::User(source) | IdentityOp::Tenant(source) => {
                Type::Optional(Box::new(Type::ModelId(source)))
            }
        };
        Ok(Some(Self::node(
            ExpressionKind::Builtin(Builtin::Identity(operation), vec![]),
            kind,
            span,
        )))
    }
}
