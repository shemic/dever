//! 权限目录由显式迁移同步，普通请求只读；已删除入口不留下有效授权键。
use crate::{
    database::{Context, Database, Error, Parameter, Sql},
    task::Scope,
};

pub async fn synchronize(
    scope: &Scope,
    database: &Database,
    permissions: &[(&str, &str, &str, &str, &str, &str, &str)],
) -> Result<(), Error> {
    let mut context = Context::default();
    let owner = context.enter();
    let result=async {
        let executor=context.on(scope,database).await?;
        executor.execute(scope,Sql::same("UPDATE _dever_permission SET active=FALSE"),vec![]).await?;
        for &(key,site,component,domain,action,method,kind) in permissions {
            executor.execute(scope,Sql::same("INSERT INTO _dever_permission(key,site,component,domain,action,active,method,kind) VALUES ($1,$2,$3,$4,$5,TRUE,$6,$7) ON CONFLICT(key) DO UPDATE SET site=excluded.site,component=excluded.component,domain=excluded.domain,action=excluded.action,method=excluded.method,kind=excluded.kind,active=TRUE"),vec![Parameter::Text(key.into()),Parameter::Text(site.into()),Parameter::Text(component.into()),Parameter::Text(domain.into()),Parameter::Text(action.into()),Parameter::Text(method.into()),Parameter::Text(kind.into())]).await?;
        }
        Ok(())
    }.await;
    let cleanup = context.finish(scope, owner, result.is_ok()).await;
    match (result, cleanup) {
        (result, Ok(())) => result,
        (Ok(_), Err(error)) => Err(error),
        (Err(primary), Err(cleanup)) => {
            scope.record_cleanup(cleanup);
            Err(primary)
        }
    }
}
