//! 只读取同一物理库和执行身份的状态，不向应用暴露队列载荷或内部错误。

use super::{Error, Kind};
use crate::{
    auth::Verified,
    collection::Map,
    database::{Executor, Parameter, Sql},
    task::Scope,
    value::Id,
};

const STATES: Sql = Sql {
    sqlite: "SELECT id,state FROM _dever_job WHERE id IN (SELECT value FROM json_each(?1))
        AND execution_tenant=?2 AND json_extract(execution,'$.kind')=?3
        AND json_extract(execution,'$.provider') IS ?4 AND json_extract(execution,'$.site') IS ?5
        AND json_extract(execution,'$.subject') IS ?6 ORDER BY id",
    postgres: "SELECT id,state FROM _dever_job WHERE id IN (SELECT jsonb_array_elements_text($1::text::jsonb))
        AND execution_tenant=$2 AND execution::jsonb->>'kind'=$3
        AND execution::jsonb->>'provider' IS NOT DISTINCT FROM $4
        AND execution::jsonb->>'site' IS NOT DISTINCT FROM $5
        AND execution::jsonb->>'subject' IS NOT DISTINCT FROM $6 ORDER BY id",
};

pub async fn states(
    executor: &mut Executor,
    scope: &Scope,
    tenant: Option<i64>,
    owner: Option<&Verified>,
    ids: &[Option<Id>],
) -> Result<Map<Id, String>, Error> {
    let mut states = Map::with_capacity(ids.len());
    if ids.iter().all(Option::is_none) {
        return Ok(states);
    }
    let encoded = serde_json::to_string(ids)
        .map_err(|err| Error::new(Kind::InvalidData, "encode Job IDs").caused_by(err))?;
    let mut parameters = vec![
        Parameter::Text(encoded),
        Parameter::Integer(tenant.unwrap_or(0)),
    ];
    match owner {
        Some(identity) => parameters.extend(
            [
                "User",
                identity.provider(),
                &identity.claims().site,
                &identity.claims().subject,
            ]
            .map(|value| Parameter::Text(value.to_owned())),
        ),
        None => parameters.extend([
            Parameter::Text("System".into()),
            Parameter::Null,
            Parameter::Null,
            Parameter::Null,
        ]),
    }
    let rows = executor
        .query(scope, STATES, parameters, |row| {
            Ok((row.get::<String>(0)?, row.get::<String>(1)?))
        })
        .await?;
    for (id, state) in rows {
        states.put(Id::from(id), state);
    }
    Ok(states)
}
