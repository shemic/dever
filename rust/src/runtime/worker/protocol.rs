//! Tokio 的帧解码器保留半帧；请求只借用现有载荷写入，不再实现帧缓冲器。
use super::{Contract, Reply};
use bytes::Buf;
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::{Value, value::RawValue};
use std::{io, time::Duration};
use tokio::{
    io::AsyncWriteExt,
    process::{ChildStdin, ChildStdout},
};
use tokio_util::codec::{FramedRead, LengthDelimitedCodec};
pub(super) const DEADLINE: Duration = Duration::from_secs(2);

pub(super) struct Channel {
    input: ChildStdin,
    output: FramedRead<ChildStdout, LengthDelimitedCodec>,
}
impl Channel {
    pub fn new(input: ChildStdin, output: ChildStdout) -> Self {
        Self {
            input,
            output: LengthDelimitedCodec::builder()
                .max_frame_length(crate::wire::MAX_BYTES)
                .new_read(output),
        }
    }
    pub async fn write(&mut self, header: &str, payload: &str, suffix: &str) -> io::Result<()> {
        let length = header.len() + payload.len() + suffix.len();
        if length > crate::wire::MAX_BYTES {
            return Err(io::Error::other("Worker request exceeds byte budget"));
        }
        let prefix = (length as u32).to_be_bytes();
        let mut bytes = prefix
            .as_slice()
            .chain(header.as_bytes())
            .chain(payload.as_bytes())
            .chain(suffix.as_bytes());
        tokio::time::timeout(DEADLINE, self.input.write_all_buf(&mut bytes)).await??;
        Ok(())
    }
    pub async fn send(&mut self, message: &Value) -> io::Result<()> {
        self.write(&message.to_string(), "", "").await
    }
    async fn read(&mut self) -> io::Result<String> {
        let bytes = self
            .output
            .next()
            .await
            .ok_or_else(|| io::Error::other("Worker closed its output"))??;
        String::from_utf8(bytes.to_vec()).map_err(|_| io::Error::other("Worker frame is not UTF-8"))
    }
    pub async fn handshake(
        &mut self,
        contract: &Contract,
        setting: &super::Setting,
    ) -> io::Result<()> {
        let mut identity = serde_json::json!({"kind":"ready", "version":"dever-component-1", "port":contract.port, "schema":contract.schema, "adapter":contract.adapter, "capabilities":contract.capabilities, "operations":contract.operations});
        identity["kind"] = "hello".into();
        let header = crate::wire::json::Json::encode(&identity).map_err(io::Error::other)?;
        super::budget(setting.shape, header.literal_shape().0)?;
        let mut header = header.into_text();
        header.pop();
        header.push_str(",\"setting\":");
        self.write(&header, &setting.text, "}").await?;
        identity["kind"] = "ready".into();
        let ready: Value =
            crate::wire::decode_dynamic(&self.read().await?, true).map_err(io::Error::other)?;
        if ready != identity {
            return Err(io::Error::other(
                "Worker handshake differs from checked Port",
            ));
        }
        let health = serde_json::json!({"kind":"health", "id":0});
        self.send(&health).await?;
        let received: Value =
            crate::wire::decode_dynamic(&self.read().await?, true).map_err(io::Error::other)?;
        if received != health {
            return Err(io::Error::other("Worker health check failed"));
        }
        Ok(())
    }
    pub async fn response(&mut self, expected: u64) -> io::Result<Reply> {
        fn identity<'de, D: serde::Deserializer<'de>>(
            decoder: D,
        ) -> Result<Option<String>, D::Error> {
            String::deserialize(decoder).map(Some)
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Frame<'a> {
            kind: String,
            id: u64,
            #[serde(default, deserialize_with = "identity")]
            error: Option<String>,
            #[serde(borrow)]
            payload: &'a RawValue,
        }
        let text = self.read().await?;
        // 整帧在协议入口验证一次；输出的具体字段和范围由生成代码解码。
        crate::wire::document::shape(&text)
            .map_err(|_| io::Error::other("invalid Worker frame structure"))?;
        let frame: Frame<'_> =
            serde_json::from_str(&text).map_err(|_| io::Error::other("invalid Worker response"))?;
        if frame.id != expected {
            return Err(io::Error::other("Worker response id is out of order"));
        }
        match (frame.kind.as_str(), frame.error) {
            ("result", None) => Ok(Reply::Result(frame.payload.get().into())),
            ("error", Some(identity)) => Ok(Reply::Error {
                identity,
                payload: frame.payload.get().into(),
            }),
            _ => Err(io::Error::other("invalid Worker response kind")),
        }
    }
    pub async fn shutdown(&mut self) -> io::Result<()> {
        let shutdown = serde_json::json!({"kind":"shutdown"});
        self.send(&shutdown).await?;
        let received: Value =
            crate::wire::decode_dynamic(&self.read().await?, true).map_err(io::Error::other)?;
        if received != shutdown {
            return Err(io::Error::other("invalid Worker shutdown response"));
        }
        Ok(())
    }
}
