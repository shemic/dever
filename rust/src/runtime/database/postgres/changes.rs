//! 一个物理库共用一条 LISTEN 连接；实际版本在写事务中持久化。
use super::super::{Error, Kind};
use futures_util::future::poll_fn;
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{Mutex, broadcast};
use tokio_postgres::{AsyncMessage, Client, Config, Connection, NoTls, config::SslMode};

type Events = broadcast::Sender<Arc<str>>;
pub(in crate::database) struct Changes {
    config: Config,
    tls: Option<crate::tls::ClientTls>,
    listener: Mutex<Option<(Client, broadcast::Receiver<Arc<str>>)>>,
}
impl Changes {
    pub(super) fn new(mut config: Config, tls: Option<crate::tls::ClientTls>) -> Self {
        config.ssl_mode(if tls.is_some() {
            SslMode::Require
        } else {
            SslMode::Disable
        });
        Self {
            config,
            tls,
            listener: Mutex::new(None),
        }
    }
    pub(in crate::database) async fn subscribe(
        &self,
    ) -> Result<broadcast::Receiver<Arc<str>>, Error> {
        let mut current = self.listener.lock().await;
        if let Some((client, events)) = current.as_ref()
            && !client.is_closed()
        {
            return Ok(events.resubscribe());
        }
        let (send, events) = broadcast::channel(128);
        let client = if let Some(tls) = &self.tls {
            let (client, connection) = self.config.connect(tls.postgres()).await?;
            tokio::spawn(drive(connection, send));
            client
        } else {
            let (client, connection) = self.config.connect(NoTls).await?;
            tokio::spawn(drive(connection, send));
            client
        };
        client
            .batch_execute("LISTEN dever_changes")
            .await
            .map_err(|e| Error::new(Kind::Connection, "cannot listen for changes").caused_by(e))?;
        let receiver = events.resubscribe();
        *current = Some((client, events));
        Ok(receiver)
    }
}
async fn drive<S, T>(mut connection: Connection<S, T>, send: Events)
where
    S: AsyncRead + AsyncWrite + Unpin,
    T: AsyncRead + AsyncWrite + Unpin,
{
    while let Some(Ok(message)) = poll_fn(|cx| connection.poll_message(cx)).await {
        if let AsyncMessage::Notification(event) = message {
            let _ = send.send(Arc::from(event.payload()));
        }
    }
}
