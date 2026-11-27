//! 业务失败与运行故障分离；故障只能由请求、命令和 Job 入口隔离。

pub mod bytes;
pub mod calendar;
pub mod decimal;
pub mod int;
pub mod parse;
pub mod secret;
pub mod text;
pub mod uuid;

/// 不透明 ID 保留原文；转换只转移 String，不猜测格式或规范化。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "wire", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "wire", serde(transparent))]
pub struct Id(String);

impl From<String> for Id {
    fn from(text: String) -> Self {
        Self(text)
    }
}
impl Id {
    pub fn into_text(self) -> String {
        self.0
    }
}

#[derive(Debug)]
pub struct FaultInfo {
    pub message: &'static str,
    pub source: &'static str,
    pub line: usize,
    pub column: usize,
}

impl std::fmt::Display for FaultInfo {
    fn fmt(&self, output: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            output,
            "{}:{}:{}: {}",
            self.source, self.line, self.column, self.message
        )
    }
}

impl std::error::Error for FaultInfo {}

// 算术和故障位置都沿用现有合同，共用静态故障载荷。
#[inline]
pub fn checked_number<T>(value: Option<T>, info: &'static FaultInfo) -> T {
    match value {
        Some(value) => value,
        None => fault(info),
    }
}

#[cold]
pub fn fault(info: &'static FaultInfo) -> ! {
    std::panic::panic_any(info)
}
