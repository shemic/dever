//! 角色修改复用所属事务，受保护角色由实际写入条件保护，失败不能留下半套授权。
use super::{Access, Error};
use crate::{
    database::{Context, Executor, Parameter, Sql},
    task::Scope,
};

pub struct Role {
    pub id: String,
    pub name: String,
    pub all_permissions: bool,
    pub permissions: Vec<String>,
}

pub struct Permission {
    pub key: String,
    pub component: String,
    pub domain: String,
    pub site: String,
    pub action: String,
    pub method: String,
    pub kind: String,
}

impl Access<'_> {
    pub async fn permission_details(
        &mut self,
        scope: &Scope,
        catalog: &crate::database::Database,
        current: bool,
    ) -> Result<Vec<Permission>, Error> {
        let keys = if current {
            self.current_permissions(scope, catalog)
                .await?
                .into_iter()
                .collect::<std::collections::BTreeSet<_>>()
        } else {
            self.permissions(scope, catalog, None, false).await?
        };
        let sql = Sql::same(
            "SELECT key,component,domain,site,action,method,kind FROM _dever_permission WHERE site=$1 AND active=TRUE ORDER BY key",
        );
        let decode = |row: &crate::database::Row<'_>| {
            Ok(Permission {
                key: row.get(0)?,
                component: row.get(1)?,
                domain: row.get(2)?,
                site: row.get(3)?,
                action: row.get(4)?,
                method: row.get(5)?,
                kind: row.get(6)?,
            })
        };
        let parameters = vec![Parameter::Text(self.identity.site().into())];
        let mut rows = if self.database.same(catalog) {
            self.context
                .on(scope, catalog)
                .await?
                .query(scope, sql, parameters, decode)
                .await?
        } else {
            catalog
                .acquire()
                .await?
                .query(scope, sql, parameters, decode)
                .await?
        };
        if self.identity.tenant().is_some() {
            rows.extend(self.context.on(scope,self.database).await?.query(scope,Sql::same("SELECT key,component,domain,site,action,'' AS method,'capability' AS kind FROM _dever_auth_capability WHERE site=$1 AND active=TRUE ORDER BY key"),vec![Parameter::Text(self.identity.site().into())],decode).await?);
        }
        rows.retain(|entry| keys.contains(&entry.key));
        Ok(rows)
    }
    pub async fn save_role(
        &mut self,
        scope: &Scope,
        catalog: &crate::database::Database,
        role: Role,
    ) -> Result<(), Error> {
        if role.id.is_empty() || role.name.is_empty() {
            return Err(Error::Invalid);
        }
        let owner = self.context.enter();
        let outcome = async {
            let available = self.permissions(scope, catalog, None, true).await?;
            if role.permissions.iter().any(|key| !available.contains(key)) {
                return Err(Error::Forbidden);
            }
            let executor = self.context.on(scope, self.database).await?;
            let site = self.identity.site();
            let changed = executor.execute(scope, Sql::same("INSERT INTO _dever_role(site,id,name,all_permissions,enabled,protected) VALUES ($1,$2,$3,$4,TRUE,FALSE) ON CONFLICT(site,id) DO UPDATE SET name=excluded.name,all_permissions=excluded.all_permissions,enabled=TRUE WHERE _dever_role.protected=FALSE"),
                vec![Parameter::Text(site.into()),Parameter::Text(role.id.clone()),Parameter::Text(role.name),Parameter::Bool(role.all_permissions)]).await?;
            if changed == 0 { return Err(Error::Forbidden); }
            executor.execute(scope, Sql::same("DELETE FROM _dever_role_permission WHERE site=$1 AND role_id=$2"), vec![Parameter::Text(site.into()),Parameter::Text(role.id.clone())]).await?;
            for key in role.permissions {
                executor.execute(scope, Sql::same("INSERT INTO _dever_role_permission(site,role_id,permission_key) VALUES ($1,$2,$3) ON CONFLICT DO NOTHING"), vec![Parameter::Text(site.into()),Parameter::Text(role.id.clone()),Parameter::Text(key)]).await?;
            }
            Ok(())
        }.await;
        finish(self.context, scope, owner, outcome).await
    }
    pub async fn grant_role(&mut self, scope: &Scope, user: i64, role: &str) -> Result<(), Error> {
        self.membership(scope, user, role, true).await
    }
    pub async fn revoke_role(&mut self, scope: &Scope, user: i64, role: &str) -> Result<(), Error> {
        self.membership(scope, user, role, false).await
    }
    async fn membership(
        &mut self,
        scope: &Scope,
        user: i64,
        role: &str,
        grant: bool,
    ) -> Result<(), Error> {
        if user <= 0 {
            return Err(Error::Invalid);
        }
        let owner = self.context.enter();
        let outcome = async {
            let executor = self.context.on(scope, self.database).await?;
            let site = self.identity.site();
            editable(executor, scope, site, role).await?;
            let sql = if grant {
                "INSERT INTO _dever_user_role(site,user_id,role_id) VALUES ($1,$2,$3) ON CONFLICT DO NOTHING"
            } else {
                "DELETE FROM _dever_user_role WHERE site=$1 AND user_id=$2 AND role_id=$3"
            };
            executor.execute(scope, Sql::same(sql), vec![
                Parameter::Text(site.into()), Parameter::Integer(user), Parameter::Text(role.into()),
            ]).await?;
            Ok(())
        }.await;
        finish(self.context, scope, owner, outcome).await
    }
    pub async fn disable_role(&mut self, scope: &Scope, role: &str) -> Result<(), Error> {
        self.change_role(scope, role, false).await
    }
    pub async fn remove_role(&mut self, scope: &Scope, role: &str) -> Result<(), Error> {
        self.change_role(scope, role, true).await
    }
    async fn change_role(&mut self, scope: &Scope, role: &str, remove: bool) -> Result<(), Error> {
        let owner = self.context.enter();
        let outcome = async {
            let executor = self.context.on(scope, self.database).await?;
            let site = self.identity.site();
            editable(executor, scope, site, role).await?;
            let sql = if remove {
                "DELETE FROM _dever_role WHERE site=$1 AND id=$2"
            } else {
                "UPDATE _dever_role SET enabled=FALSE WHERE site=$1 AND id=$2"
            };
            executor
                .execute(
                    scope,
                    Sql::same(sql),
                    vec![Parameter::Text(site.into()), Parameter::Text(role.into())],
                )
                .await?;
            Ok(())
        }
        .await;
        finish(self.context, scope, owner, outcome).await
    }
}
pub(super) async fn finish<T>(
    context: &mut Context,
    scope: &Scope,
    owner: bool,
    outcome: Result<T, Error>,
) -> Result<T, Error> {
    let success = outcome.is_ok();
    match (outcome, context.finish(scope, owner, success).await) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), Ok(())) => Err(error),
        (Ok(_), Err(error)) => Err(error.into()),
        (Err(error), Err(cleanup)) => Err(Error::Database(
            crate::database::Error::new(
                crate::database::Kind::Database,
                "authorization transaction cleanup failed",
            )
            .caused_by(error)
            .with_cause(cleanup),
        )),
    }
}

pub struct RoleInfo {
    pub role: Role,
    pub enabled: bool,
    pub protected: bool,
}
pub enum Selector<'a> {
    All,
    Id(&'a str),
    User(i64),
}
impl Access<'_> {
    pub async fn roles(
        &mut self,
        scope: &Scope,
        selector: Selector<'_>,
    ) -> Result<Vec<RoleInfo>, Error> {
        let (id, user) = match selector {
            Selector::All => (Parameter::Null, Parameter::Null),
            Selector::Id(id) => (Parameter::Text(id.into()), Parameter::Null),
            Selector::User(user) if user > 0 => (Parameter::Null, Parameter::Integer(user)),
            Selector::User(_) => return Err(Error::Invalid),
        };
        let rows=self.context.on(scope,self.database).await?.query(scope,Sql::same(
            "SELECT r.id,r.name,r.all_permissions,r.enabled,r.protected,g.permission_key FROM _dever_role r LEFT JOIN _dever_role_permission g ON g.site=r.site AND g.role_id=r.id WHERE r.site=$1 AND (CAST($2 AS TEXT) IS NULL OR r.id=$2) AND (CAST($3 AS BIGINT) IS NULL OR EXISTS(SELECT 1 FROM _dever_user_role u WHERE u.site=r.site AND u.role_id=r.id AND u.user_id=$3)) ORDER BY r.id,g.permission_key"
        ),vec![Parameter::Text(self.identity.site().into()),id,user],|row|Ok((RoleInfo {role:Role {id:row.get(0)?,name:row.get(1)?,all_permissions:row.get(2)?,permissions:Vec::new()},enabled:row.get(3)?,protected:row.get(4)?},row.get::<Option<String>>(5)?))).await?;
        let mut roles: Vec<RoleInfo> = Vec::new();
        for (info, key) in rows {
            if roles
                .last()
                .is_none_or(|previous| previous.role.id != info.role.id)
            {
                roles.push(info);
            }
            if let Some(key) = key {
                roles.last_mut().unwrap().role.permissions.push(key);
            }
        }
        Ok(roles)
    }
    pub async fn current_permissions(
        &mut self,
        scope: &Scope,
        catalog: &crate::database::Database,
    ) -> Result<Vec<String>, Error> {
        let user = self.identity.user().ok_or(Error::Forbidden)?;
        let available = self.permissions(scope, catalog, None, false).await?;
        let grants=self.context.on(scope,self.database).await?.query(scope,Sql::same(
            "SELECT DISTINCT CASE WHEN r.all_permissions=TRUE THEN NULL ELSE g.permission_key END FROM _dever_user_role u JOIN _dever_role r ON r.site=u.site AND r.id=u.role_id LEFT JOIN _dever_role_permission g ON g.site=r.site AND g.role_id=r.id WHERE u.site=$1 AND u.user_id=$2 AND r.enabled=TRUE AND (r.all_permissions=TRUE OR g.permission_key IS NOT NULL)"
        ),vec![Parameter::Text(self.identity.site().into()),Parameter::Integer(user)],|row|row.get::<Option<String>>(0)).await?;
        if grants.iter().any(Option::is_none) {
            return Ok(available.into_iter().collect());
        }
        let grants = grants
            .into_iter()
            .flatten()
            .collect::<std::collections::BTreeSet<_>>();
        Ok(available
            .into_iter()
            .filter(|key| grants.contains(key))
            .collect())
    }
}

/// 同一事务内读取并锁定角色；成员关系不存在时撤销仍成功。
async fn editable(
    executor: &mut Executor,
    scope: &Scope,
    site: &str,
    role: &str,
) -> Result<(), Error> {
    let protected = executor
        .query_one(
            scope,
            Sql {
                sqlite: "SELECT protected FROM _dever_role WHERE site=$1 AND id=$2",
                postgres: "SELECT protected FROM _dever_role WHERE site=$1 AND id=$2 FOR UPDATE",
            },
            vec![Parameter::Text(site.into()), Parameter::Text(role.into())],
            |row| row.get::<bool>(0),
        )
        .await?;
    match protected {
        None => Err(Error::NotFound),
        Some(true) => Err(Error::Forbidden),
        Some(false) => Ok(()),
    }
}
