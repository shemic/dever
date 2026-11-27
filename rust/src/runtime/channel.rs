//! 共享有界通道；排队、唤醒、取消和关闭排空直接使用 async-channel。
use async_channel::{Receiver, RecvError, SendError, Sender};
use std::future::Future;

#[derive(Debug)]
pub struct Channel<T> {
    sender: Sender<T>,
    receiver: Receiver<T>,
}

impl<T> Clone for Channel<T> {
    fn clone(&self) -> Self {
        Self {
            sender: self.sender.clone(),
            receiver: self.receiver.clone(),
        }
    }
}

impl<T> Channel<T> {
    pub fn new(capacity: i64) -> Result<Self, &'static str> {
        if !(1..=65536).contains(&capacity) {
            return Err("channel capacity must be within 1..65536");
        }
        let (sender, receiver) = async_channel::bounded(capacity as usize);
        Ok(Self { sender, receiver })
    }

    #[inline]
    pub fn send(&self, value: T) -> impl Future<Output = Result<(), SendError<T>>> {
        self.sender.send(value)
    }

    #[inline]
    pub fn receive(&self) -> impl Future<Output = Result<T, RecvError>> {
        // 直接返回库的 Future，语言层在调用位置把关闭排空结果转为 null。
        self.receiver.recv()
    }

    pub fn close(&self) {
        self.sender.close();
    }
}
