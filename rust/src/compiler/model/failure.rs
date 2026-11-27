//! 错误义务只存在于编译期；调用处将摘要编号映射到实际值，不改变运行时表示。

use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ErrorValue {
    pub tokens: BTreeSet<usize>,
    pub guaranteed: bool,
    pub fields: BTreeMap<usize, ErrorValue>,
    pub variants: BTreeMap<usize, ErrorValue>,
    pub sequence: Option<ErrorSequence>,
    /// run 只保存输入义务；wait 才兑现目标合同，stop 不能证明工作已经执行。
    pub task: Option<Vec<ErrorValue>>,
    pub group: Vec<(usize, Vec<ErrorValue>)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ErrorSequence {
    Known(Vec<ErrorValue>),
    Unknown(Box<ErrorValue>),
}

pub struct FailureSummary {
    pub inputs: Vec<ErrorValue>,
    pub output: Option<ErrorValue>,
    /// 并发取消路径尚未处理的输入；捕获调用失败不能兑现成功路径的处理承诺。
    pub interrupted: BTreeSet<usize>,
}

impl ErrorValue {
    pub fn fields(values: impl IntoIterator<Item = (usize, Self)>) -> Self {
        let fields = values.into_iter().collect::<BTreeMap<_, _>>();
        Self {
            tokens: fields
                .values()
                .flat_map(|value| value.tokens.iter().copied())
                .collect(),
            guaranteed: fields.values().any(|value| value.guaranteed),
            fields,
            ..Self::default()
        }
    }

    pub fn variants(values: impl IntoIterator<Item = (usize, Self)>) -> Self {
        let variants = values.into_iter().collect::<BTreeMap<_, _>>();
        Self {
            tokens: variants
                .values()
                .flat_map(|value| value.tokens.iter().copied())
                .collect(),
            guaranteed: !variants.is_empty() && variants.values().all(|value| value.guaranteed),
            variants,
            ..Self::default()
        }
    }

    pub fn sequence(sequence: ErrorSequence) -> Self {
        let element = sequence.element();
        let guaranteed = matches!(&sequence, ErrorSequence::Known(values) if values.iter().any(|value| value.guaranteed));
        Self {
            tokens: element.tokens,
            guaranteed,
            sequence: Some(sequence),
            ..Self::default()
        }
    }

    pub fn merge(&mut self, other: &Self) {
        self.tokens.extend(&other.tokens);
        self.guaranteed &= other.guaranteed;
        self.fields.retain(|index, value| {
            if let Some(other) = other.fields.get(index) {
                value.merge(other);
                true
            } else {
                false
            }
        });
        for (index, value) in &other.variants {
            if let Some(previous) = self.variants.get_mut(index) {
                previous.merge(value);
            } else {
                self.variants.insert(*index, value.clone());
            }
        }
        self.sequence = match (&self.sequence, &other.sequence) {
            (Some(a), Some(b)) => {
                let mut element = a.element();
                element.merge(&b.element());
                Some(ErrorSequence::Unknown(Box::new(element)))
            }
            _ => None,
        };
    }
}

impl ErrorSequence {
    pub fn element(&self) -> ErrorValue {
        match self {
            Self::Unknown(value) => value.as_ref().clone(),
            Self::Known(values) => {
                let mut elements = values.iter();
                let mut result = elements.next().cloned().unwrap_or_default();
                for value in elements {
                    result.merge(value);
                }
                result
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ApiError {
    Invalid,
    Unauthorized,
    Forbidden,
    NotFound,
    Conflict,
    TooManyRequests,
}

impl ApiError {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "Invalid" => Some(Self::Invalid),
            "Unauthorized" => Some(Self::Unauthorized),
            "Forbidden" => Some(Self::Forbidden),
            "NotFound" => Some(Self::NotFound),
            "Conflict" => Some(Self::Conflict),
            "TooManyRequests" => Some(Self::TooManyRequests),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Failure {
    Api(ApiError),
    Choice(usize, usize),
}
