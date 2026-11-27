//! 管理操作是显式 CLI；普通请求从不创建、迁移或启用租户。
use super::*;
impl Storage {
    pub async fn migrate_tenant(&self, scope: &Scope, tenant: i64) -> Result<(), Error> {
        if tenant <= 0 {
            return Err(Error::new(Kind::InvalidData, "tenant id must be positive"));
        }
        let directories = self
            .registry
            .directories
            .as_ref()
            .ok_or_else(|| Error::new(Kind::InvalidData, "tenant storage is not configured"))?;
        let first = directories
            .iter()
            .flatten()
            .next()
            .ok_or_else(|| Error::new(Kind::InvalidData, "no tenant models"))?;
        self.control().acquire().await?.execute(scope, Sql::same("INSERT INTO _dever_tenant_database(id,state,revision) VALUES ($1,'preparing','') ON CONFLICT(id) DO UPDATE SET state='preparing'"), vec![Parameter::Integer(tenant)]).await?;
        for (index, directory) in directories.iter().enumerate() {
            let Some(directory) = directory else {
                continue;
            };
            let database = directory.physical(scope, tenant, true).await?;
            let schema = &self.registry.schemas[index];
            prepare_schema(scope, &database, schema.tenant, schema.tenant_plans, true).await?;
            if self.registry.authorization && index == self.registry.control {
                prepare_schema(scope, &database, &schema::ROLES, &[None; 4], true).await?;
            }
        }
        self.control()
            .acquire()
            .await?
            .execute(
                scope,
                Sql::same(
                    "UPDATE _dever_tenant_database SET state='ready',revision=$1 WHERE id=$2",
                ),
                vec![
                    Parameter::Text(first.revision.clone()),
                    Parameter::Integer(tenant),
                ],
            )
            .await?;
        Ok(())
    }
    pub async fn component(
        &self,
        scope: &Scope,
        tenant: i64,
        component: &str,
        enabled: bool,
    ) -> Result<(), AuthError> {
        if tenant <= 0 {
            return Err(AuthError::Invalid);
        }
        let mut executor = self.control().acquire().await?;
        let rows=executor.query(scope,Sql::same("SELECT EXISTS(SELECT 1 FROM _dever_tenant_database WHERE id=$1),EXISTS(SELECT 1 FROM _dever_permission WHERE component=$2 AND active=TRUE)"),vec![Parameter::Integer(tenant),Parameter::Text(component.into())],|row|Ok((row.get::<bool>(0)?,row.get::<bool>(1)?))).await?;
        if rows != [(true, true)] {
            return Err(AuthError::NotFound);
        }
        executor.execute(scope,Sql::same("INSERT INTO _dever_tenant_component(tenant,component,enabled) VALUES ($1,$2,$3) ON CONFLICT(tenant,component) DO UPDATE SET enabled=excluded.enabled"),vec![Parameter::Integer(tenant),Parameter::Text(component.into()),Parameter::Bool(enabled)]).await?;
        Ok(())
    }
    pub async fn ready_tenants(&self, scope: &Scope) -> Result<Vec<i64>, Error> {
        self.control()
            .acquire()
            .await?
            .query(
                scope,
                Sql::same("SELECT id FROM _dever_tenant_database WHERE state='ready' ORDER BY id"),
                vec![],
                |row| row.get(0),
            )
            .await
    }
}
