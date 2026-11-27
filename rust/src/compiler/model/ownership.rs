//! 输出前确定持有方式；生成器只落实决策，不再按变量名称猜最后一次使用。

use crate::syntax::source::Span;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Storage {
    Owned,
    Borrowed,
    Unused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Copy,
    Borrow,
    Move,
    Clone,
}

pub struct Ownership {
    /// 并发借用临时返回值时，先保存拥有的值直到整组结束。
    pub temporaries: HashSet<*const super::Expression>,
    pub parameters: Vec<Storage>,
    pub locals: Vec<Storage>,
    pub reads: HashMap<Span, Access>,
    /// 同一列头在每行分别求值，单元格位置区分这些实际使用点。
    pub filters: HashMap<Span, HashMap<Span, Access>>,
    pub projections: HashMap<usize, Access>,
    pub outputs: Vec<Access>,
}
