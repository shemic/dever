//! 下载只保留当前帧；关闭流即释放响应和在途许可，错误只交付一次。
use super::*;
use crate::stream::AsyncStream;
use futures_util::stream;
use http_body_util::BodyExt;
use hyper::body::{Body, Incoming};
use tokio::sync::OwnedSemaphorePermit;

#[derive(Clone, Debug)]
pub struct StreamResponse<T> {
    pub status: i64,
    pub headers: Vec<super::super::Header>,
    pub body: AsyncStream<T>,
}

struct Download {
    incoming: Incoming,
    pending: Bytes,
    client: HttpClient,
    _permit: OwnedSemaphorePermit,
    forbidden: bool,
    _upload: Option<tokio_util::sync::DropGuard>,
}

impl HttpClient {
    pub async fn open<T: Send + 'static>(
        &self,
        request: Request,
        convert: fn(io::Result<Bytes>) -> T,
    ) -> io::Result<StreamResponse<T>> {
        let state = &self.0;
        let request = wire::request(request, &state.limits, Some(&state.origin))?.map(Either::Left);
        self.open_request(request, convert, None).await
    }

    pub(super) async fn open_request<T: Send + 'static>(
        &self,
        request: hyper::Request<upload::Body>,
        convert: fn(io::Result<Bytes>) -> T,
        upload: Option<tokio_util::sync::DropGuard>,
    ) -> io::Result<StreamResponse<T>> {
        let state = &self.0;
        let (response, permit) = tokio::select! {
            biased;
            () = state.protocol.cancel.cancelled() => return Err(closed()),
            result = tokio::time::timeout(state.limits.timeout, async {
                let permit = state.requests.clone().acquire_owned().await.map_err(|_| closed())?;
                let response = state.client.request(request).await.map_err(protocol_error)?;
                Ok::<_, io::Error>((response, permit))
            }) => result.map_err(|_| timed_out())??,
        };
        let (parts, incoming) = response.into_parts();
        wire::response_head(&parts, &state.limits)?;
        let download = Download {
            incoming,
            pending: Bytes::new(),
            client: self.clone(),
            _permit: permit,
            forbidden: matches!(parts.status.as_u16(), 204 | 205 | 304),
            _upload: upload,
        };
        let body = AsyncStream::new(stream::unfold(Some(download), move |state| async move {
            let mut state = state?;
            match state.read().await {
                Ok(Some(bytes)) => {
                    // 最后一块交付时归还许可，不要求调用方为清理再拉取一次。
                    let remaining = if state.pending.is_empty() && state.incoming.is_end_stream() {
                        None
                    } else {
                        Some(state)
                    };
                    Some((Ok(convert(Ok(bytes))), remaining))
                }
                Ok(None) => None,
                Err(error) => Some((Ok(convert(Err(error))), None)),
            }
        }));
        Ok(StreamResponse {
            status: i64::from(parts.status.as_u16()),
            headers: wire::received(&parts.headers),
            body,
        })
    }
}

impl Download {
    async fn read(&mut self) -> io::Result<Option<Bytes>> {
        let client = &self.client.0;
        let read = async {
            loop {
                if !self.pending.is_empty() {
                    return Ok(Some(
                        self.pending.split_to(self.pending.len().min(client.chunk)),
                    ));
                }
                let Some(frame) = self.incoming.frame().await else {
                    return Ok(None);
                };
                match frame.map_err(io::Error::other)?.into_data() {
                    Ok(bytes) => {
                        if self.forbidden && !bytes.is_empty() {
                            return Err(invalid("invalid HTTP response body for status"));
                        }
                        self.pending = bytes;
                    }
                    Err(frame) => {
                        // 与完整响应共用尾部预算；协议引擎负责帧类型，不重做解析。
                        let trailers = frame.trailers_ref().unwrap();
                        wire::response_headers(trailers, &client.limits, 0)?;
                    }
                }
            }
        };
        tokio::select! {
            biased;
            () = client.protocol.cancel.cancelled() => Err(closed()),
            result = tokio::time::timeout(client.read, read) => result.map_err(|_| {
                io::Error::new(io::ErrorKind::TimedOut, "HTTP response read timed out")
            })?,
        }
    }
}
