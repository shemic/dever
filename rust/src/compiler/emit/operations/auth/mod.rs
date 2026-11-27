//! 授权直接调用既有 Access；只在入口建身份，业务沿同一事务读取实时权限。
use super::*;
use crate::compiler::emit::AppendCode;

pub(crate) fn declarations(program: &Program, text: &mut String) {
    if !program
        .functions
        .iter()
        .any(|f| f.effects.authorization || f.effects.session)
    {
        return;
    }
    text.push_str("fn authorization_failure(error:dever_runtime::auth::Error)->Failure {use dever_runtime::auth::Error;match error {Error::Invalid=>Failure::Api(ApiError::Invalid),Error::Unauthorized=>Failure::Api(ApiError::Unauthorized),Error::Forbidden=>Failure::Api(ApiError::Forbidden),Error::NotFound=>Failure::Api(ApiError::NotFound),Error::Conflict=>Failure::Api(ApiError::Conflict),Error::Database(error)=>database_failure(error),error@Error::InvalidProvider=>database_failure(dever_runtime::database::Error::new(dever_runtime::database::Kind::InvalidData,\"invalid authentication provider\").caused_by(error))}}\n");
}

impl Writer<'_> {
    pub(in crate::compiler::emit) fn request(
        &mut self,
        operation: RequestOp,
        values: &[Expression],
    ) {
        let method = match operation {
            RequestOp::Site => "site",
            RequestOp::RequestId => "request_id",
            RequestOp::Method => "method",
            RequestOp::Path => "path",
            RequestOp::ClientAddress => "client_address",
            RequestOp::Header => "header",
            RequestOp::SetHeader => "set_header",
            RequestOp::Cookie => "cookie",
            RequestOp::SecretCookie => "secret_cookie",
            RequestOp::SetCookie => "set_cookie",
            RequestOp::SetSecretCookie => "set_secret_cookie",
        };
        if values.len() == 3 {
            self.put("{let (cookie_name,cookie_value,options)=(");
            for value in values {
                self.expression(value, false);
                self.put(",");
            }
            self.put(");");
        }
        self.output
            .text
            .append_code(format_args!("request_context.{method}("));
        for (index, value) in values.iter().enumerate() {
            if index == 2 {
                self.put("dever_runtime::api::CookieOptions{path:&options.f0,domain:options.f1.as_deref(),same_site:match options.f2{");
                let Type::Named(options) = value.value_type else {
                    unreachable!()
                };
                let Shape::Record(fields) = &self.program.definitions[options].shape else {
                    unreachable!()
                };
                let Type::Named(same_site) = fields[2].kind else {
                    unreachable!()
                };
                for (variant, name) in ["Strict", "Lax", "None"].iter().enumerate() {
                    self.output.text.append_code(format_args!(
                        "{}=>dever_runtime::api::SameSite::{name},",
                        types::variant(self.program, same_site, variant)
                    ));
                }
                self.put("},secure:options.f3,http_only:options.f4,max_age:options.f5}");
            } else if values.len() == 3 {
                self.put(if index == 0 {
                    "cookie_name"
                } else {
                    "cookie_value"
                });
            } else {
                self.expression(value, false);
            }
            self.put(",");
        }
        self.put(")");
        if operation.fallible() {
            self.put(".map_err(|error|Failure::Api(match error {dever_runtime::api::RequestError::Invalid=>ApiError::Invalid,dever_runtime::api::RequestError::Forbidden=>ApiError::Forbidden}))?");
        } else if operation != RequestOp::ClientAddress {
            self.put(".to_owned()");
        }
        if values.len() == 3 {
            self.put("}");
        }
    }

    pub(in crate::compiler::emit) fn session(
        &mut self,
        operation: SessionOp,
        values: &[Expression],
    ) {
        if operation == SessionOp::ClearCookie {
            self.put("session.clear_cookie()");
            return;
        }
        let method = if operation == SessionOp::Issue {
            "issue"
        } else {
            "issue_cookie"
        };
        self.output
            .text
            .append_code(format_args!("session.{method}("));
        for value in values {
            self.expression(value, true);
            self.put(",");
        }
        self.put(").map_err(authorization_failure)?");
    }
    pub(in crate::compiler::emit) fn authorization(
        &mut self,
        operation: AuthOp,
        values: &[Expression],
        output: &Type,
    ) {
        use AuthOp::*;
        self.put("{");
        // 实参先求值，再借用事务上下文；不改变参数失败与副作用的先后顺序。
        let mut arguments = Vec::new();
        for value in values {
            let name = self.temp();
            self.output.text.append_code(format_args!("let {name}="));
            self.expression(value, operation == SaveRole);
            if matches!(value.value_type, Type::ModelId(_)) {
                self.put(".0");
            }
            self.put(";");
            arguments.push(name);
        }
        self.put("(async {let mut access=database.storage.access(identity,db_context)?;");
        match operation {
            Permissions | CurrentPermissions => {
                self.output.text.append_code(format_args!("let rows=access.permission_details(task_scope,database.storage.control(),{}).await?;Ok::<_,dever_runtime::auth::Error>(rows.into_iter().map(|value|", operation == CurrentPermissions));
                let Type::List(inner) = output else {
                    unreachable!()
                };
                self.output.text.append_code(format_args!(
                    "{}{{",
                    types::name(inner, Storage::Owned, self.program)
                ));
                for (index, name) in [
                    "key",
                    "component",
                    "domain",
                    "site",
                    "action",
                    "method",
                    "kind",
                ]
                .iter()
                .enumerate()
                {
                    self.output
                        .text
                        .append_code(format_args!("f{index}:value.{name},"));
                }
                self.put("}).collect())");
            }
            Roles | Role | UserRoles | HasProtectedRoles => {
                self.put("let rows=access.roles(task_scope,dever_runtime::auth::Selector::");
                match operation {
                    Roles => self.put("All"),
                    Role => self
                        .output
                        .text
                        .append_code(format_args!("Id(&{})", arguments[0])),
                    _ => self
                        .output
                        .text
                        .append_code(format_args!("User({})", arguments[0])),
                }
                self.put(").await?;Ok::<_,dever_runtime::auth::Error>(");
                if operation == HasProtectedRoles {
                    self.put("rows.iter().any(|row|row.protected))");
                } else {
                    let kind = match output {
                        Type::List(inner) | Type::Optional(inner) => inner,
                        _ => unreachable!(),
                    };
                    self.put("rows.into_iter()");
                    if operation == Role {
                        self.put(".next()");
                    }
                    self.output.text.append_code(format_args!(".map(|value|{}{{f0:value.role.id,f1:identity.site().to_owned(),f2:value.role.name,f3:value.role.all_permissions,f4:value.enabled,f5:value.protected,f6:value.role.permissions}})", types::name(kind,Storage::Owned,self.program)));
                    if operation != Role {
                        self.put(".collect()");
                    }
                    self.put(")");
                }
            }
            SaveRole => {
                self.output.text.append_code(format_args!("access.save_role(task_scope,database.storage.control(),dever_runtime::auth::Role{{id:{},name:{},all_permissions:{},permissions:{}}}).await", arguments[0],arguments[1],arguments[2],arguments[3]));
            }
            GrantRole | RevokeRole => {
                let method = if operation == GrantRole {
                    "grant_role"
                } else {
                    "revoke_role"
                };
                self.output.text.append_code(format_args!(
                    "access.{method}(task_scope,{},&{}).await",
                    arguments[0], arguments[1]
                ));
            }
            DisableRole | DeleteRole => {
                let method = if operation == DisableRole {
                    "disable_role"
                } else {
                    "remove_role"
                };
                self.output.text.append_code(format_args!(
                    "access.{method}(task_scope,&{}).await",
                    arguments[0]
                ));
            }
            RegisterCapability | RemoveCapability => {
                let method = if operation == RegisterCapability {
                    "register_capability"
                } else {
                    "remove_capability"
                };
                self.output.text.append_code(format_args!("access.{method}(task_scope,database.storage.control(),*entry_namespace,{}).await", arguments[0]));
            }
        }
        self.put("}).await.map_err(authorization_failure)?}");
    }
}
