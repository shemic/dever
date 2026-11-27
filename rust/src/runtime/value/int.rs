//! 复用 Rust 的溢出检查，共用故障处理，避免在生成源码中展开每次运算。

use super::{FaultInfo, checked_number};

macro_rules! binary {
    ($($name:ident => $checked:ident),+ $(,)?) => {$(
        #[inline]
        pub fn $name(left: i64, right: i64, info: &'static FaultInfo) -> i64 {
            checked_number(left.$checked(right), info)
        }
    )+};
}

binary! {
    add => checked_add,
    sub => checked_sub,
    mul => checked_mul,
    div => checked_div,
    rem => checked_rem,
}

#[inline]
pub fn neg(value: i64, info: &'static FaultInfo) -> i64 {
    checked_number(value.checked_neg(), info)
}
