//! 名称、类型和规则证明；诊断保留违反合同的位置。

pub mod rules;
pub mod types;

pub mod calls;

pub mod constants;
mod dependencies;
mod effects;
mod failure;
pub mod ownership;
pub mod program;
mod value;
pub mod wire;
