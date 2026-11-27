//! 固定数量 worker 轮询已就绪的租户队列，不为每个租户常驻一组任务或连接。
use super::*;
use crate::auth::{self, tenant::Storage};

pub(super) enum Queues {
    Single {
        database: Database,
        tenant: Option<i64>,
    },
    Tenants {
        storage: Storage,
        binding: usize,
    },
}
#[derive(Default)]
pub(super) struct Cursor {
    pending: std::vec::IntoIter<i64>,
    current: Option<i64>,
    worked: bool,
}
impl Cursor {
    pub(super) fn should_pause(&mut self, claimed: bool) -> bool {
        self.worked |= claimed;
        // 空租户不能阻塞后面的队列；只有整轮没有领到任务才等下一次轮询。
        self.pending.len() == 0 && !std::mem::take(&mut self.worked)
    }
}
pub(super) struct Selected {
    pub database: Database,
    pub tenant: Option<i64>,
}
impl Queues {
    pub(super) async fn next(
        &self,
        scope: &Scope,
        cursor: &mut Cursor,
        available: &mut Option<Executor>,
    ) -> Result<Option<Selected>, Error> {
        match self {
            Self::Single { database, tenant } => Ok(Some(Selected {
                database: database.clone(),
                tenant: *tenant,
            })),
            Self::Tenants { storage, binding } => {
                if cursor.pending.len() == 0 {
                    cursor.pending = storage.ready_tenants(scope).await?.into_iter();
                }
                let Some(id) = cursor.pending.next() else {
                    return Ok(None);
                };
                // 先归还上一租户的连接，有限池预算才能容纳下一个物理库。
                if cursor.current != Some(id) {
                    drop(available.take());
                }
                cursor.current = Some(id);
                let selected = match storage.select_id(scope, id).await {
                    Ok(selected) => selected,
                    Err(auth::Error::Forbidden) => return Ok(None), // 目录读取后租户被停用，不再领取。
                    Err(auth::Error::Database(error)) => return Err(error),
                    Err(error) => return Err(Error::new(Kind::InvalidData, error.to_string())),
                };
                Ok(Some(Selected {
                    database: selected.model(*binding)?.clone(),
                    tenant: Some(id),
                }))
            }
        }
    }
}
pub fn start_tenants<Handler, Work>(
    scope: &Scope,
    storage: Storage,
    binding: usize,
    config: Config,
    entries: &'static [Entry],
    schedules: Vec<Schedule>,
    handler: Handler,
) -> Result<Workers, Error>
where
    Handler: Fn(Arc<Claim>, Executor, Scope) -> Work + Send + Sync + 'static,
    Work: Future<Output = Result<Executor, Failure>> + Send + 'static,
{
    config.validate(
        entries.iter().map(|entry| entry.policy),
        storage.global(binding).connections(),
        !storage.global(binding).is_postgres(),
    )?;
    validate_schedules(entries, &schedules)?;
    launch(
        scope,
        State {
            queues: Queues::Tenants { storage, binding },
            config,
            entries,
            schedules,
        },
        handler,
    )
}
