//! Hyper 按背压拉取上传源；完整正文继续用 Full，不为普通请求增加装箱。
use super::*;
use crate::{http::StreamRequest, stream::AsyncStream};
use futures_util::{Stream, stream};
use http_body_util::{Full, StreamBody};
use hyper::body::Frame;
use std::pin::Pin;
use tokio_util::sync::CancellationToken;

type Frames = Pin<Box<dyn Stream<Item = io::Result<Frame<Bytes>>> + Send>>;
pub(super) type Body = Either<Full<Bytes>, StreamBody<Frames>>;

struct Source<T>(AsyncStream<T>);
impl<T> Drop for Source<T> {
    fn drop(&mut self) {
        self.0.close();
    }
}

impl HttpClient {
    pub async fn open_stream<T: Send + 'static>(
        &self,
        request: StreamRequest<T>,
        outgoing: fn(T) -> io::Result<Bytes>,
        incoming: fn(io::Result<Bytes>) -> T,
    ) -> io::Result<StreamResponse<T>> {
        let state = &self.0;
        let cancel = state.protocol.cancel.child_token();
        let guard = cancel.clone().drop_guard();
        let body = body(request.body, outgoing, state.chunk, state.read, cancel);
        let request = wire::request_body(
            request.method,
            request.target,
            request.headers,
            Either::Right(body),
            &state.limits,
            Some(&state.origin),
        )?;
        self.open_request(request, incoming, Some(guard)).await
    }
}

fn body<T: Send + 'static>(
    source: AsyncStream<T>,
    convert: fn(T) -> io::Result<Bytes>,
    chunk: usize,
    read: Duration,
    cancel: CancellationToken,
) -> StreamBody<Frames> {
    let frames = stream::unfold(Some(Source(source)), move |state| {
        let cancel = cancel.clone();
        async move {
            let source = state?;
            let pull = async {
                loop {
                    let Some(value) = source.0.next().await.map_err(|error| {
                        io::Error::other(format!("HTTP upload stream: {error:?}"))
                    })?
                    else {
                        return Ok(None);
                    };
                    let bytes = convert(value)?;
                    if bytes.len() > chunk {
                        return Err(invalid("HTTP upload chunk exceeds byte limit"));
                    }
                    if !bytes.is_empty() {
                        return Ok(Some(bytes));
                    }
                    // 空块不能占满执行器，也不能重新开始当前块的读取期限。
                    tokio::task::yield_now().await;
                }
            };
            let result = tokio::select! {
                biased;
                () = cancel.cancelled() => Err(closed()),
                result = tokio::time::timeout(read, pull) => match result {
                    Ok(result) => result,
                    Err(_) => Err(timed_out()),
                },
            };
            match result {
                Ok(Some(bytes)) => Some((Ok(Frame::data(bytes)), Some(source))),
                Ok(None) => None,
                Err(error) => Some((Err(error), None)),
            }
        }
    });
    StreamBody::new(Box::pin(frames) as Frames)
}
