//! 入队只保存已认证来源；执行时重跑项目 verify，并与物理队列的租户核对。
use super::{Claim, Execution, Failure};
use crate::auth::{self, Claims, Identity, Verified};

impl Execution {
    pub fn user(identity: &Verified, permission: String) -> Self {
        let claims = identity.claims();
        Self::User {
            provider: identity.provider().into(),
            subject: claims.subject.clone(),
            session: claims.session.clone(),
            site: claims.site.clone(),
            tenant: claims.tenant.clone(),
            tenant_id: identity.tenant(),
            permission,
        }
    }
}
impl Claim {
    /// 持久字段在此解码和核对物理租户；有 Provider 的 User 才进入异步重验。
    pub fn decode_execution(&self, queue_tenant: Option<i64>) -> Result<Execution, Failure> {
        // Execution 只有固定标量字段；直接解码一次，不复制原文再做通用 JSON 扫描。
        let execution: Execution =
            crate::wire::decode(&self.execution, true, true).map_err(Failure::blocked)?;
        if execution.tenant() != queue_tenant || self.execution_tenant != queue_tenant.unwrap_or(0)
        {
            return Err(Failure::blocked(
                "Job execution tenant differs from its queue",
            ));
        }
        Ok(execution)
    }

    /// 返回的身份仍须检查当前入口权限；System 返回 None，不构造虚假的 HTTP 用户。
    pub async fn revalidate(
        &self,
        queue_tenant: Option<i64>,
        verify: impl AsyncFnOnce(&str, &Claims) -> Result<Identity, auth::Error>,
    ) -> Result<(Option<Verified>, Option<String>), Failure> {
        match self.decode_execution(queue_tenant)? {
            Execution::System { .. } => Ok((None, None)),
            Execution::User {
                provider,
                subject,
                session,
                site,
                tenant,
                tenant_id,
                permission,
            } => {
                let claims = Claims {
                    subject,
                    session,
                    site,
                    tenant,
                };
                let identity = auth::revalidate(&provider, claims, async |claims| {
                    verify(&provider, claims).await
                })
                .await
                .map_err(|cause| match cause {
                    auth::Error::Database(_) => Failure::handler(cause),
                    _ => Failure::blocked(cause),
                })?;
                if identity.tenant() != tenant_id {
                    return Err(Failure::blocked("Job identity changed tenant"));
                }
                Ok((Some(identity), Some(permission)))
            }
        }
    }
}
