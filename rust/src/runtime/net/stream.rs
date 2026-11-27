//! 按需拉取，错误只交付一次；结束释放内部别名，不关闭调用方仍持有的资源。
use super::{Listener, Socket};
use crate::{Bytes, io::read_limit, stream::AsyncStream};
use futures_util::stream;
use std::io;

impl Socket {
    pub fn chunks<T: Send + 'static>(
        &self,
        limit: i64,
        convert: fn(io::Result<Bytes>) -> T,
    ) -> io::Result<AsyncStream<T>> {
        let limit = read_limit(limit)?;
        self.check_open()?;
        Ok(AsyncStream::new(stream::unfold(
            Some(self.clone()),
            move |socket| async move {
                let socket = socket?;
                match socket.read_chunk(limit).await {
                    Ok(Some(bytes)) => Some((Ok(convert(Ok(bytes))), Some(socket))),
                    Ok(None) => None,
                    Err(error) => Some((Ok(convert(Err(error))), None)),
                }
            },
        )))
    }
}

impl Listener {
    pub fn connections<T: Send + 'static>(
        &self,
        convert: fn(io::Result<Socket>) -> T,
    ) -> AsyncStream<T> {
        AsyncStream::new(stream::unfold(
            Some(self.clone()),
            move |listener| async move {
                let listener = listener?;
                match listener.accept().await {
                    Ok(socket) => Some((Ok(convert(Ok(socket))), Some(listener))),
                    Err(error) => Some((Ok(convert(Err(error))), None)),
                }
            },
        ))
    }
}
