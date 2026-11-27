//! 正文持有路由任务；客户端断开即取消，正常 EOF 等待任务及其后代收尾。
use super::{reply::Content, *};
use crate::task::Task;
use futures_util::{FutureExt, Stream, stream};
use http_body_util::{BodyExt, StreamBody};
use hyper::body::Frame;
use std::{panic::AssertUnwindSafe, pin::Pin};
use tokio::time::Instant;

pub(super) type Handler = Task<Result<(), String>>;
pub(super) type Body = StreamBody<Pin<Box<dyn Stream<Item = io::Result<Frame<Bytes>>> + Send>>>;

pub(super) async fn completed(task: &mut Handler) -> io::Result<()> {
    match AssertUnwindSafe(task).catch_unwind().await {
        Ok(Ok(result)) => result.map_err(io::Error::other),
        Ok(Err(error)) => Err(io::Error::other(format!("HTTP handler task: {error:?}"))),
        Err(fault) => Err(io::Error::other(crate::wire::task_fault(&fault))),
    }
}

#[cfg(test)]
#[test]
fn completed_handler_keeps_native_io_failure() {
    crate::task::run(true, 1, async |scope| {
        let mut handler: Handler = scope
            .spawn_leaf(async {
                std::panic::panic_any(io::Error::other("stream source failed"));
            })
            .unwrap();
        let error = completed(&mut handler).await.unwrap_err();
        assert_eq!(error.to_string(), "stream source failed");
        Ok::<_, ()>(())
    })
    .unwrap()
    .unwrap();
}

struct ResponseBody {
    content: Content,
    task: Option<Handler>,
    reply: HttpReply,
    live: Live,
    activity: Instant,
    heartbeat: Instant,
}
impl Drop for ResponseBody {
    fn drop(&mut self) {
        self.reply.cancel();
    }
}

pub(super) fn body(content: Content, task: Option<Handler>, reply: HttpReply, live: Live) -> Body {
    let now = Instant::now();
    let state = ResponseBody {
        content,
        task,
        reply,
        live,
        activity: now,
        heartbeat: now,
    };
    StreamBody::new(Box::pin(stream::try_unfold(state, |mut state| async move {
        match state.next().await {
            Ok(Some(bytes)) => Ok(Some((Frame::data(bytes), state))),
            Ok(None) => Ok(None),
            Err(error) => {
                service::log("stream", &error.to_string());
                Err(error)
            }
        }
    }))
        as Pin<Box<dyn Stream<Item = io::Result<Frame<Bytes>>> + Send>>)
}

impl ResponseBody {
    async fn next(&mut self) -> io::Result<Option<Bytes>> {
        loop {
            let sse = matches!(self.content, Content::Stream(_, true));
            let read = async {
                match &mut self.content {
                    Content::Full(body) => body.frame().await.map(|frame| {
                        frame
                            .unwrap()
                            .into_data()
                            .expect("Full contains data frames")
                    }),
                    Content::Stream(receiver, _) => receiver.recv().await,
                }
            };
            tokio::select! {
                biased;
                result = async { completed(self.task.as_mut().unwrap()).await }, if self.task.is_some() => {
                    self.task = None;
                    result?;
                }
                () = tokio::time::sleep_until(self.activity + self.live.idle), if !sse => {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "HTTP response idle timeout"));
                }
                bytes = read => {
                    if bytes.as_ref().is_some_and(Bytes::is_empty) {
                        tokio::task::yield_now().await;
                        continue;
                    }
                    if bytes.is_some() {
                        self.activity = Instant::now();
                        self.heartbeat = self.activity;
                        return Ok(bytes);
                    }
                    if let Some(mut task) = self.task.take() {
                        tokio::time::timeout_at(self.activity + self.live.idle, completed(&mut task)).await
                            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "HTTP handler finish timed out"))??;
                    }
                    return Ok(None);
                }
                () = tokio::time::sleep_until(self.heartbeat + self.live.heartbeat), if sse => {
                    self.heartbeat = Instant::now();
                    return Ok(Some(Bytes::from_static(b": heartbeat\n\n")));
                }
            }
        }
    }
}
