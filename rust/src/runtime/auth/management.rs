//! 显式管理入口初始化受保护 Owner；业务授权 API 不暴露此能力。
use super::{Error, roles::finish};
use crate::{
    database::{Context, Database, Parameter, Sql},
    task::Scope,
};

pub async fn initialize_owner(
    scope: &Scope,
    database: &Database,
    site: &str,
    user: i64,
) -> Result<(), Error> {
    if site.is_empty() || user <= 0 {
        return Err(Error::Invalid);
    }
    let mut context = Context::default();
    let owner = context.enter();
    let outcome = async {
        let executor = context.on(scope, database).await?;
        // 冲突分支在数据库内锁定现有行，不能先查后写覆盖业务创建的同名角色。
        let rows = executor.query(scope, Sql::same(
            "INSERT INTO _dever_role(site,id,name,all_permissions,enabled,protected)
             VALUES ($1,'owner','Owner',TRUE,TRUE,TRUE)
             ON CONFLICT(site,id) DO UPDATE SET id=excluded.id
             WHERE _dever_role.protected=TRUE RETURNING id"
        ), vec![Parameter::Text(site.into())], |row| row.get::<String>(0)).await?;
        if rows.is_empty() { return Err(Error::Conflict); }
        executor.execute(scope, Sql::same(
            "INSERT INTO _dever_user_role(site,user_id,role_id) VALUES ($1,$2,'owner') ON CONFLICT DO NOTHING"
        ), vec![Parameter::Text(site.into()), Parameter::Integer(user)]).await?;
        Ok(())
    }.await;
    finish(&mut context, scope, owner, outcome).await
}
