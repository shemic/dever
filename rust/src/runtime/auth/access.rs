//! 用户、站点和物理库在入口绑定一次；每次授权读取当前角色和有效目录。
use super::{Error, Verified, tenant::Selection};
use crate::{
    database::{Context, Database, Parameter, Sql},
    task::Scope,
};
use std::collections::BTreeSet;

pub struct Access<'a> {
    pub(super) identity: &'a Verified,
    pub(super) database: &'a Database,
    pub(super) context: &'a mut Context,
}
impl<'a> Access<'a> {
    pub fn global(
        identity: &'a Verified,
        database: &'a Database,
        context: &'a mut Context,
    ) -> Result<Self, Error> {
        if identity.tenant().is_some() {
            return Err(Error::Forbidden);
        }
        Ok(Self {
            identity,
            database,
            context,
        })
    }
    pub fn tenant(
        identity: &'a Verified,
        selection: &'a Selection,
        context: &'a mut Context,
    ) -> Result<Self, Error> {
        if identity.tenant() != Some(selection.tenant()) {
            return Err(Error::Forbidden);
        }
        Ok(Self {
            identity,
            database: selection.database(),
            context,
        })
    }
    pub async fn authorize(
        &mut self,
        scope: &Scope,
        catalog: &Database,
        key: &str,
    ) -> Result<(), Error> {
        let user = self.identity.user().ok_or(Error::Forbidden)?;
        if self.identity.tenant().is_some() && key.starts_with("capability:") {
            return self
                .capability_permission(scope, catalog, key, user)
                .await?
                .then_some(())
                .ok_or(Error::Forbidden);
        }
        // 全局目录与角色同库时直接由一次查询判定，不物化只用于判空的权限集合。
        // 物理租户与独立目录仍分别读取，不能把目录连接切入业务事务。
        let local = self.identity.tenant().is_none() && self.database.same(catalog);
        if !local {
            let enabled = if self.identity.tenant().is_none() {
                catalog.acquire().await?.query_one(scope, Sql::same(
                    "SELECT EXISTS(SELECT 1 FROM _dever_permission WHERE site=$1 AND key=$2 AND active=TRUE)",
                ), vec![Parameter::Text(self.identity.site().into()), Parameter::Text(key.into())], |row| row.get::<bool>(0)).await?
                    .expect("EXISTS returns one row")
            } else {
                self.tenant_permission(scope, catalog, key).await?
            };
            if !enabled {
                return Err(Error::Forbidden);
            }
        }
        let sql = Sql::same(if local {
            "SELECT EXISTS(SELECT 1 FROM _dever_user_role u JOIN _dever_role r ON r.site=u.site AND r.id=u.role_id WHERE u.site=$1 AND u.user_id=$2 AND r.enabled=TRUE AND (r.all_permissions=TRUE OR EXISTS(SELECT 1 FROM _dever_role_permission g WHERE g.site=r.site AND g.role_id=r.id AND g.permission_key=$3)) AND EXISTS(SELECT 1 FROM _dever_permission p WHERE p.site=u.site AND p.key=$3 AND p.active=TRUE))"
        } else {
            "SELECT EXISTS(SELECT 1 FROM _dever_user_role u JOIN _dever_role r ON r.site=u.site AND r.id=u.role_id WHERE u.site=$1 AND u.user_id=$2 AND r.enabled=TRUE AND (r.all_permissions=TRUE OR EXISTS(SELECT 1 FROM _dever_role_permission g WHERE g.site=r.site AND g.role_id=r.id AND g.permission_key=$3)))"
        });
        let result = self
            .context
            .on(scope, self.database)
            .await?
            .query_one(
                scope,
                sql,
                vec![
                    Parameter::Text(self.identity.site().into()),
                    Parameter::Integer(user),
                    Parameter::Text(key.into()),
                ],
                |row| row.get::<bool>(0),
            )
            .await?;
        if result.expect("EXISTS returns one row") {
            Ok(())
        } else {
            Err(Error::Forbidden)
        }
    }
    pub(super) async fn permissions(
        &mut self,
        scope: &Scope,
        catalog: &Database,
        key: Option<&str>,
        lock_capabilities: bool,
    ) -> Result<BTreeSet<String>, Error> {
        let sql = Sql::same(
            "SELECT key FROM _dever_permission p WHERE site=$1 AND active=TRUE AND (CAST($2 AS TEXT) IS NULL OR key=$2) AND (CAST($3 AS BIGINT) IS NULL OR EXISTS(SELECT 1 FROM _dever_tenant_component c WHERE c.tenant=$3 AND c.component=p.component AND c.enabled=TRUE))",
        );
        let parameters = vec![
            Parameter::Text(self.identity.site().into()),
            key.map_or(Parameter::Null, |key| Parameter::Text(key.into())),
            self.identity
                .tenant()
                .map_or(Parameter::Null, Parameter::Integer),
        ];
        let values = if self.database.same(catalog) {
            // 平台目录与角色在同一库时复用当前连接，不能再占一个池名额。
            self.context
                .on(scope, catalog)
                .await?
                .query(scope, sql, parameters, |row| row.get::<String>(0))
                .await?
        } else {
            catalog
                .acquire()
                .await?
                .query(scope, sql, parameters, |row| row.get::<String>(0))
                .await?
        };
        let mut values = values.into_iter().collect::<BTreeSet<_>>();
        if let Some(tenant) = self.identity.tenant() {
            values.extend(
                self.capability_permissions(scope, catalog, tenant, key, lock_capabilities)
                    .await?,
            );
        }
        Ok(values)
    }
}
