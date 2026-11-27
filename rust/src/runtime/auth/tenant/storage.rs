//! 编译器提供固定的 Model 分组，入口只选择物理库，不反射业务字段。
use super::*;
use crate::{
    auth::{Access, schema},
    database::{Context, Plan, config::Config},
};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, path::Path, sync::Arc};
mod manage;

#[derive(Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub database: String,
    #[serde(default = "pool_limit")]
    pub max_pools: usize,
    #[serde(default = "idle_limit")]
    pub idle_timeout_ms: u64,
}
fn pool_limit() -> usize {
    32
}
fn idle_limit() -> u64 {
    300_000
}

pub struct Schema {
    pub all: &'static [(&'static str, Sql)],
    pub all_plans: &'static [Option<&'static Plan>],
    pub global: &'static [(&'static str, Sql)],
    pub global_plans: &'static [Option<&'static Plan>],
    pub tenant: &'static [(&'static str, Sql)],
    pub tenant_plans: &'static [Option<&'static Plan>],
}
#[derive(Clone)]
pub struct Storage {
    registry: Arc<Registry>,
    selected: Option<Arc<Vec<Option<Selection>>>>,
}
struct Registry {
    platforms: Vec<Database>,
    control: usize,
    directories: Option<Vec<Option<Directory>>>,
    schemas: &'static [Schema],
    authorization: bool,
}
impl Storage {
    pub async fn open(
        scope: &Scope,
        root: &Path,
        configs: &[(&str, &Config)],
        schemas: &'static [Schema],
        tenant: Option<&Settings>,
        authorization: bool,
        prepare: bool,
    ) -> Result<Self, Error> {
        let control_name = tenant.map_or("default", |t| t.database.as_str());
        let control = configs.iter().position(|(name, _)| *name == control_name);
        if (tenant.is_some() || authorization) && control.is_none() {
            return Err(Error::new(
                Kind::Connection,
                "configured control database is missing",
            ));
        }
        // 无认证或租户时 control 不会读取，仍保留确定的普通数据库索引。
        let control = control.unwrap_or(0);
        let mut platforms = Vec::new();
        for (index, (_, config)) in configs.iter().enumerate() {
            let database = config.open(root, prepare).await?;
            let schema = &schemas[index];
            let (tables, plans) = if tenant.is_some() {
                (schema.global, schema.global_plans)
            } else {
                (schema.all, schema.all_plans)
            };
            prepare_schema(scope, &database, tables, plans, prepare).await?;
            platforms.push(database);
        }
        if authorization {
            prepare_schema(
                scope,
                &platforms[control],
                &schema::CATALOG,
                &[None; 2],
                prepare,
            )
            .await?;
            prepare_schema(
                scope,
                &platforms[control],
                &schema::ROLES,
                &[None; 4],
                prepare,
            )
            .await?;
        }
        let directories = if let Some(tenant) = tenant {
            prepare_schema(
                scope,
                &platforms[control],
                &[("_dever_tenant_database", CATALOG)],
                &[None],
                prepare,
            )
            .await?;
            let mut revision = Sha256::new();
            for (index, schema) in schemas.iter().enumerate() {
                hash(&mut revision, configs[index].0);
                for ((name, sql), plan) in schema.tenant.iter().zip(schema.tenant_plans) {
                    hash(&mut revision, name);
                    hash(
                        &mut revision,
                        if platforms[index].is_postgres() {
                            sql.postgres
                        } else {
                            sql.sqlite
                        },
                    );
                    if let Some(plan) = plan {
                        hash(&mut revision, plan.seed_revision);
                        for step in plan.migrations {
                            hash(&mut revision, step.name);
                            hash(&mut revision, step.revision);
                        }
                    }
                }
            }
            if authorization {
                for (name, sql) in schema::ROLES {
                    hash(&mut revision, name);
                    hash(&mut revision, sql.sqlite);
                    hash(&mut revision, sql.postgres);
                }
            }
            let revision = format!("{:x}", revision.finalize());
            let configs_only = configs
                .iter()
                .map(|(_, config)| *config)
                .collect::<Vec<_>>();
            let mut locations = BTreeSet::new();
            let mut directories: Vec<Option<Directory>> = Vec::new();
            for (index, schema) in schemas.iter().enumerate() {
                if schema.tenant.is_empty() && !(authorization && index == control) {
                    directories.push(None);
                    continue;
                }
                let backend = configs[index]
                    .1
                    .tenant_backend(root, scope, prepare, &configs_only)
                    .await?;
                if !locations.insert(backend.location()) {
                    return Err(Error::new(
                        Kind::Connection,
                        "tenant database locations overlap",
                    ));
                }
                let mut directory = Directory::new(
                    platforms[control].clone(),
                    backend,
                    revision.clone(),
                    schema.tenant,
                    (
                        tenant.max_pools,
                        Duration::from_millis(tenant.idle_timeout_ms),
                    ),
                )?;
                directory.roles = authorization && index == control;
                directory.binding = index;
                if let Some(first) = directories.iter().flatten().next() {
                    directory.pools = first.pools.clone();
                }
                directories.push(Some(directory));
            }
            Some(directories)
        } else {
            None
        };
        Ok(Self {
            registry: Arc::new(Registry {
                platforms,
                control,
                directories,
                schemas,
                authorization,
            }),
            selected: None,
        })
    }
    pub fn global(&self, index: usize) -> &Database {
        &self.registry.platforms[index]
    }
    pub fn control(&self) -> &Database {
        self.global(self.registry.control)
    }
    pub fn tenant_enabled(&self) -> bool {
        self.registry.directories.is_some()
    }
    pub fn tenant(&self) -> Option<i64> {
        self.selected
            .as_ref()
            .and_then(|s| s.iter().flatten().next())
            .map(Selection::tenant)
    }
    pub fn model(&self, index: usize) -> Result<&Database, Error> {
        if !self.tenant_enabled() {
            return Ok(self.global(index));
        }
        self.selected
            .as_ref()
            .and_then(|selected| selected[index].as_ref())
            .map(Selection::database)
            .ok_or_else(|| Error::new(Kind::InvalidData, "trusted tenant identity is required"))
    }
    pub async fn select(&self, scope: &Scope, identity: &Verified) -> Result<Self, AuthError> {
        match identity.tenant() {
            Some(tenant) => self.select_id(scope, tenant).await,
            None => Ok(Self {
                registry: self.registry.clone(),
                selected: None,
            }),
        }
    }
    pub async fn select_id(&self, scope: &Scope, tenant: i64) -> Result<Self, AuthError> {
        if tenant <= 0 {
            return Err(AuthError::Invalid);
        }
        let directories = self
            .registry
            .directories
            .as_ref()
            .ok_or(AuthError::Forbidden)?;
        let first = directories
            .iter()
            .flatten()
            .next()
            .ok_or(AuthError::Forbidden)?;
        first.ready(scope, tenant).await?;
        let mut selected = Vec::with_capacity(directories.len());
        for directory in directories {
            let selection = match directory {
                Some(directory) => Some(directory.cached(scope, tenant).await?),
                None => None,
            };
            selected.push(selection);
        }
        Ok(Self {
            registry: self.registry.clone(),
            selected: Some(Arc::new(selected)),
        })
    }
    pub async fn require_components(
        &self,
        scope: &Scope,
        tenant: i64,
        components: &[&str],
    ) -> Result<(), Error> {
        let mut catalog = self.control().acquire().await?;
        for component in components {
            if !component_enabled(&mut catalog, scope, tenant, component).await? {
                return Err(Error::new(
                    Kind::Constraint,
                    format!("tenant component '{component}' is disabled"),
                ));
            }
        }
        Ok(())
    }
    pub fn access<'a>(
        &'a self,
        identity: &'a Verified,
        context: &'a mut Context,
    ) -> Result<Access<'a>, AuthError> {
        match &self.selected {
            Some(selected) => Access::tenant(
                identity,
                selected[self.registry.control]
                    .as_ref()
                    .ok_or(AuthError::Forbidden)?,
                context,
            ),
            None => Access::global(identity, self.control(), context),
        }
    }
    #[cfg(feature = "job")]
    pub async fn authorize_job(
        &self,
        scope: &Scope,
        identity: &Verified,
        permission: &str,
        executor: crate::database::Executor,
    ) -> Result<crate::database::Executor, AuthError> {
        if executor.belongs_to(self.authorization()?) {
            let mut context = Context::from_executor(executor);
            self.access(identity, &mut context)?
                .authorize(scope, self.control(), permission)
                .await?;
            Ok(context.into_executor()?)
        } else {
            // 命名业务库不占用角色库事务；相同物理库时则复用队列已有连接。
            self.access(identity, &mut Context::default())?
                .authorize(scope, self.control(), permission)
                .await?;
            Ok(executor)
        }
    }
    pub fn authorization(&self) -> Result<&Database, Error> {
        if self.selected.is_some() {
            self.model(self.registry.control)
        } else {
            Ok(self.control())
        }
    }
}
pub(in crate::auth) async fn component_enabled(
    catalog: &mut crate::database::Executor,
    scope: &Scope,
    tenant: i64,
    component: &str,
) -> Result<bool, Error> {
    Ok(catalog.query_one(scope, Sql::same(
        "SELECT EXISTS(SELECT 1 FROM _dever_tenant_component WHERE tenant=$1 AND component=$2 AND enabled=TRUE)"
    ), vec![Parameter::Integer(tenant), Parameter::Text(component.into())], |row| row.get::<bool>(0))
        .await?.expect("EXISTS returns one row"))
}
fn hash(hasher: &mut Sha256, value: &str) {
    hasher.update((value.len() as u64).to_le_bytes());
    hasher.update(value.as_bytes());
}
async fn prepare_schema(
    scope: &Scope,
    database: &Database,
    tables: &'static [(&'static str, Sql)],
    plans: &'static [Option<&'static Plan>],
    prepare: bool,
) -> Result<(), Error> {
    // 空 global 分组的库也须打开：租户目录要核对其真实路径，显式迁移负责创建。
    let mut executor = database.acquire().await?;
    if tables.is_empty() {
        return Ok(());
    }
    if prepare {
        executor
            .migrate_group(
                scope,
                tables
                    .iter()
                    .zip(plans)
                    .map(|(&(name, sql), &plan)| (name, sql, plan))
                    .collect(),
            )
            .await
    } else {
        executor.verify_schema(scope, tables).await
    }
}
