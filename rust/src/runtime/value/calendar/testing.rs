//! 仅测试产物启用。每例独立进程共享业务时钟，真实超时仍交给 Tokio。
use super::DateTime;
use std::sync::{
    OnceLock,
    atomic::{AtomicI64, Ordering},
};

static NOW: OnceLock<AtomicI64> = OnceLock::new();

pub fn start() -> Result<(), &'static str> {
    let value = DateTime::system_now()?.millis();
    NOW.set(AtomicI64::new(value))
        .map_err(|_| "test clock already started")
}

pub(super) fn now() -> Option<i64> {
    NOW.get().map(|clock| clock.load(Ordering::SeqCst))
}

pub fn advance(millis: i64) -> Result<(), &'static str> {
    if millis < 0 {
        return Err("test clock advance must be nonnegative");
    }
    NOW.get()
        .ok_or("test clock is inactive")?
        .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |value| {
            value.checked_add(millis)
        })
        .map(|_| ())
        .map_err(|_| "test clock advance overflows")
}
