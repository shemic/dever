//! 自动 API 保留 Incoming 至鉴权完成；正文预算和尾部校验复用同一协议边界。
use super::{limits::Checked, wire};
use bytes::Bytes;
use http_body_util::{BodyExt, Limited};
use hyper::body::Incoming;
use std::{io, sync::Arc};

pub struct Body {
    pub(super) incoming: Incoming,
    pub(super) limits: Arc<Checked>,
}
impl Body {
    pub async fn collect(self) -> io::Result<Bytes> {
        wire::body(self.incoming, &self.limits).await
    }
    pub fn stream(
        self,
        limit: usize,
    ) -> impl futures_util::Stream<Item = io::Result<Bytes>> + Send {
        futures_util::stream::try_unfold(
            (Limited::new(self.incoming, limit), self.limits),
            |(mut body, limits)| async move {
                while let Some(frame) = body.frame().await {
                    let frame = frame.map_err(io::Error::other)?;
                    match frame.into_data() {
                        Ok(bytes) => return Ok(Some((bytes, (body, limits)))),
                        Err(frame) => {
                            if let Ok(trailers) = frame.into_trailers() {
                                wire::response_headers(&trailers, &limits, 0)?;
                            }
                        }
                    }
                }
                Ok(None)
            },
        )
    }
}
