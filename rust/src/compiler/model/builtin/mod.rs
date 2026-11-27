//! 已检查原语的固定身份，不维护动态操作注册表。
use super::*;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Enqueue {
    Immediate,
    Scheduled,
    // 带载荷的提交项给出 key 与 payload 字段下标；无载荷时输入直接是 List<Text>。
    Many(Option<(usize, usize)>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Builtin {
    Worker {
        entry: String,
        contract: String,
        target: usize,
        setting: Option<usize>,
    },
    Command {
        entry: String,
        timeout_ms: u64,
        output_limit: usize,
        error: usize,
    },
    Test(TestOp),
    Request(super::RequestOp),
    Session(super::SessionOp),
    Authorization(super::AuthOp),
    Identity(super::IdentityOp),
    Enqueue {
        job: usize,
        error: usize,
        mode: Enqueue,
    },
    JobStates {
        error: usize,
        system: bool,
    },
    ModelUuid,
    ModelNow,
    ModelInput {
        write: bool,
        record: usize,
        field: usize,
    },
    Database {
        relations: Vec<usize>,
        record: usize,
        error: usize,
        operation: DatabaseOp,
    },
    Length,
    Append,
    Get,
    Contains,
    Put,
    Remove,
    Entries,
    BytesFromText,
    BytesToText,
    BytesFromBase64,
    BytesFromInts,
    BytesAt,
    BytesSlice,
    BytesConcat,
    Json(JsonOp),
    Standard(StandardOp),
    Calendar(CalendarOp),
    Clock(ClockOp),
    Task(TaskOp),
    Channel(ChannelOp),
    Stream(StreamOp),
}
