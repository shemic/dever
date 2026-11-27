use super::{Context, Database, Error, Kind, Parameter, Sql};
use crate::task::Scope;

fn topic(model: &str, key: String) -> Result<String, Error> {
    if key.is_empty() || key.len() > 256 || key.contains('\0') {
        return Err(Error::new(Kind::InvalidData, "invalid change key"));
    }
    Ok(format!("{model}:{key}"))
}
impl Context {
    pub async fn notify_change(
        &mut self,
        scope: &Scope,
        db: &Database,
        model: &str,
        key: String,
    ) -> Result<(), Error> {
        if !db.is_postgres() {
            return Err(Error::new(
                Kind::Database,
                "change notifications require PostgreSQL",
            ));
        }
        let topic = topic(model, key)?;
        self.on(scope,db).await?.execute(scope,Sql {sqlite:"",postgres:"WITH changed AS (INSERT INTO _dever_changes(topic,revision) VALUES ($1,gen_random_uuid()::text) ON CONFLICT(topic) DO UPDATE SET revision=excluded.revision RETURNING topic) SELECT pg_notify('dever_changes',topic) FROM changed"},vec![Parameter::Text(topic)]).await?;
        Ok(())
    }
    pub async fn wait_change(
        &mut self,
        scope: &Scope,
        db: &Database,
        model: &str,
        key: String,
        since: Option<String>,
    ) -> Result<String, Error> {
        #[cfg(not(feature = "postgres"))]
        {
            let _ = (scope, db, model, key, since);
            Err(Error::new(
                Kind::Database,
                "change notifications require PostgreSQL",
            ))
        }
        #[cfg(feature = "postgres")]
        {
            let super::Backend::Postgres(pg) = db.0.as_ref() else {
                return Err(Error::new(
                    Kind::Database,
                    "change notifications require PostgreSQL",
                ));
            };
            if self.transaction {
                return Err(Error::new(
                    Kind::Database,
                    "cannot wait for changes in a transaction",
                ));
            }
            let topic = topic(model, key)?;
            self.current = None;
            let mut events = tokio::time::timeout(pg.timeout, pg.changes.subscribe())
                .await
                .map_err(|_| Error::new(Kind::Timeout, "change listener connection timed out"))??;
            let read = async || -> Result<String, Error> {
                let mut executor = db.acquire().await?;
                Ok(executor
                    .query_one(
                        scope,
                        Sql {
                            sqlite: "",
                            postgres: "SELECT revision FROM _dever_changes WHERE topic=$1",
                        },
                        vec![Parameter::Text(topic.clone())],
                        |row| row.get::<String>(0),
                    )
                    .await?
                    .unwrap_or_else(|| "0".into()))
            };
            let revision = read().await?;
            if since.as_ref() != Some(&revision) {
                return Ok(revision);
            }
            let signal = async {
                loop {
                    match events.recv().await {
                        Ok(key) if key.as_ref() != topic => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                            return Err(Error::new(
                                Kind::Connection,
                                "change listener disconnected",
                            ));
                        }
                        _ => return Ok(()),
                    }
                }
            };
            match tokio::time::timeout(std::time::Duration::from_secs(15), signal).await {
                Err(_) => Ok(revision),
                Ok(result) => {
                    result?;
                    read().await
                }
            }
        }
    }
}
