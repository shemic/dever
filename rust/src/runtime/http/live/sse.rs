//! SSE 只序列化声明的事件字段；传输、背压与心跳使用已有流式回复。
use super::*;
use std::fmt::Write;

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub event: String,
    pub data: String,
    pub id: Option<String>,
    pub retry_ms: Option<i64>,
}
impl HttpReply {
    pub async fn start_sse(&self, mut headers: Vec<Header>) -> io::Result<()> {
        if headers
            .iter()
            .any(|header| header.name.eq_ignore_ascii_case("content-type"))
        {
            return Err(invalid("SSE owns the Content-Type header"));
        }
        headers.push(Header {
            name: "content-type".into(),
            value: Bytes::from_static(b"text/event-stream"),
        });
        self.start_as(200, headers, true).await
    }
    pub async fn send_event(&self, event: Event) -> io::Result<()> {
        if event.event.contains(['\r', '\n', '\0'])
            || event
                .id
                .as_ref()
                .is_some_and(|id| id.contains(['\r', '\n', '\0']))
            || event.retry_ms.is_some_and(|value| value < 0)
        {
            return Err(invalid("invalid SSE event, id or retry"));
        }
        let mut text = String::new();
        if !event.event.is_empty() {
            writeln!(text, "event: {}", event.event).unwrap();
        }
        if let Some(id) = event.id {
            writeln!(text, "id: {id}").unwrap();
        }
        if let Some(retry) = event.retry_ms {
            writeln!(text, "retry: {retry}").unwrap();
        }
        // SSE 把 CR、LF 和 CRLF 都视为换行；每行只写一个 data 字段。
        for line in event
            .data
            .replace("\r\n", "\n")
            .replace('\r', "\n")
            .split('\n')
        {
            writeln!(text, "data: {line}").unwrap();
        }
        text.push('\n');
        self.send(Bytes::from(text), true).await
    }
}
