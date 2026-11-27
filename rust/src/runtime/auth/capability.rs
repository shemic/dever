//! capability 归当前可信租户及入口命名空间；撤销与清理角色授权使用同一事务。
use super::{Access, Error, roles::finish, tenant::component_enabled};
use crate::{
    database::{Database, Parameter, Sql},
    task::Scope,
};

/// 生成入口提供的源码组件与领域，不能从请求参数构造。
#[derive(Clone, Copy)]
pub struct Namespace {
    pub component: &'static str,
    pub domain: &'static str,
}

impl Access<'_> {
    pub async fn register_capability(
        &mut self,
        scope: &Scope,
        catalog: &Database,
        namespace: Namespace,
        id: crate::value::uuid::Uuid,
    ) -> Result<String, Error> {
        self.capability_namespace(scope, catalog, &namespace)
            .await?;
        let action = id.to_string();
        let site = self.identity.site();
        let key = format!(
            "capability:{}.{}.{site}.{action}",
            namespace.component, namespace.domain
        );
        let owner = self.context.enter();
        let outcome = async {
            self.context.on(scope, self.database).await?.execute(scope, Sql::same(
                "INSERT INTO _dever_auth_capability(key,component,domain,site,action,active) VALUES ($1,$2,$3,$4,$5,TRUE) ON CONFLICT(key) DO UPDATE SET active=TRUE"
            ), vec![Parameter::Text(key.clone()), Parameter::Text(namespace.component.into()),
                Parameter::Text(namespace.domain.into()), Parameter::Text(site.into()), Parameter::Text(action)]).await?;
            Ok(key)
        }.await;
        finish(self.context, scope, owner, outcome).await
    }

    pub async fn remove_capability(
        &mut self,
        scope: &Scope,
        catalog: &Database,
        namespace: Namespace,
        id: crate::value::uuid::Uuid,
    ) -> Result<(), Error> {
        self.capability_namespace(scope, catalog, &namespace)
            .await?;
        let key = format!(
            "capability:{}.{}.{}.{id}",
            namespace.component,
            namespace.domain,
            self.identity.site()
        );
        let owner = self.context.enter();
        let outcome = async {
            let executor = self.context.on(scope, self.database).await?;
            executor
                .execute(
                    scope,
                    Sql::same("UPDATE _dever_auth_capability SET active=FALSE WHERE key=$1"),
                    vec![Parameter::Text(key.clone())],
                )
                .await?;
            executor
                .execute(
                    scope,
                    Sql::same("DELETE FROM _dever_role_permission WHERE permission_key=$1"),
                    vec![Parameter::Text(key)],
                )
                .await?;
            Ok(())
        }
        .await;
        finish(self.context, scope, owner, outcome).await
    }

    async fn capability_namespace(
        &self,
        scope: &Scope,
        catalog: &Database,
        namespace: &Namespace,
    ) -> Result<(), Error> {
        let tenant = self.identity.tenant().ok_or(Error::Forbidden)?;
        if component_enabled(
            &mut catalog.acquire().await?,
            scope,
            tenant,
            namespace.component,
        )
        .await?
        {
            Ok(())
        } else {
            Err(Error::Forbidden)
        }
    }

    /// 普通入口目录及租户组件状态在控制库一次判定。
    pub(super) async fn tenant_permission(
        &mut self,
        scope: &Scope,
        catalog: &Database,
        key: &str,
    ) -> Result<bool, Error> {
        let tenant = self.identity.tenant().expect("tenant authorization branch");
        Ok(catalog.acquire().await?.query_one(scope, Sql::same(
            "SELECT EXISTS(SELECT 1 FROM _dever_permission p WHERE site=$1 AND key=$2 AND active=TRUE AND EXISTS(SELECT 1 FROM _dever_tenant_component c WHERE c.tenant=$3 AND c.component=p.component AND c.enabled=TRUE))"
        ), vec![Parameter::Text(self.identity.site().into()), Parameter::Text(key.into()), Parameter::Integer(tenant)],
            |row| row.get::<bool>(0)).await?.expect("EXISTS returns one row"))
    }

    /// 能力与角色在同一租户库读取；控制库连接仍不进入业务事务。
    pub(super) async fn capability_permission(
        &mut self,
        scope: &Scope,
        catalog: &Database,
        key: &str,
        user: i64,
    ) -> Result<bool, Error> {
        let tenant = self.identity.tenant().expect("tenant authorization branch");
        let permission = self.context.on(scope, self.database).await?.query_one(scope, Sql::same(
            "SELECT c.component,EXISTS(SELECT 1 FROM _dever_user_role u JOIN _dever_role r ON r.site=u.site AND r.id=u.role_id WHERE u.site=$1 AND (r.all_permissions=TRUE OR EXISTS(SELECT 1 FROM _dever_role_permission g WHERE g.site=r.site AND g.role_id=r.id AND g.permission_key=$2)) AND u.user_id=$3 AND r.enabled=TRUE) FROM _dever_auth_capability c WHERE c.site=$1 AND c.key=$2 AND c.active=TRUE"
        ), vec![Parameter::Text(self.identity.site().into()), Parameter::Text(key.into()), Parameter::Integer(user)],
            |row| Ok((row.get::<String>(0)?, row.get::<bool>(1)?))).await?;
        let Some((component, allowed)) = permission else {
            return Ok(false);
        };
        // 即使角色无权也读取组件状态，保留目录查询失败的传播。
        Ok(
            component_enabled(&mut catalog.acquire().await?, scope, tenant, &component).await?
                && allowed,
        )
    }

    pub(super) async fn capability_permissions(
        &mut self,
        scope: &Scope,
        catalog: &Database,
        tenant: i64,
        key: Option<&str>,
        lock: bool,
    ) -> Result<Vec<String>, Error> {
        // 赋权时锁定已注册的 capability，避免并发撤销后又写回旧 grants。
        let read = "SELECT key,component FROM _dever_auth_capability WHERE site=$1 AND active=TRUE AND (CAST($2 AS TEXT) IS NULL OR key=$2) ORDER BY key";
        let sql = Sql {
            sqlite: read,
            postgres: if lock {
                "SELECT key,component FROM _dever_auth_capability WHERE site=$1 AND active=TRUE AND (CAST($2 AS TEXT) IS NULL OR key=$2) ORDER BY key FOR SHARE"
            } else {
                read
            },
        };
        let entries = self
            .context
            .on(scope, self.database)
            .await?
            .query(
                scope,
                sql,
                vec![
                    Parameter::Text(self.identity.site().into()),
                    key.map_or(Parameter::Null, |key| Parameter::Text(key.into())),
                ],
                |row| Ok((row.get::<String>(0)?, row.get::<String>(1)?)),
            )
            .await?;
        if entries.is_empty() {
            return Ok(Vec::new());
        }
        let enabled = catalog.acquire().await?.query(scope, Sql::same(
            "SELECT component FROM _dever_tenant_component WHERE tenant=$1 AND enabled=TRUE"
        ), vec![Parameter::Integer(tenant)], |row| row.get::<String>(0)).await?
            .into_iter().collect::<std::collections::HashSet<_>>();
        Ok(entries
            .into_iter()
            .filter_map(|(key, component)| enabled.contains(&component).then_some(key))
            .collect())
    }
}
