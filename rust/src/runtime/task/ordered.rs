//! 并发 loop 直接展开已验证的库组合；避免借用式异步闭包在泛型边界的 Send 推导限制。
pub use futures_util::{StreamExt, TryFutureExt, stream::FuturesUnordered};
use std::collections::VecDeque;

/// limit 已由语言类型/范围边界证明；来源保持串行，有容量时先填充窗口，满后等待完成项。
#[macro_export]
macro_rules! ordered_loop {
    ($error:ty, $limit:expr, $pull:expr, $work:expr, $accept:expr $(,)?) => {
        async {
            use $crate::task::ordered::{TryFutureExt as _, StreamExt as _};
            let limit = $limit;
            let mut pull = $pull;
            let work = $work;
            let mut accept = $accept;
            let mut pending = $crate::task::ordered::FuturesUnordered::new();
            let mut ready = std::collections::VecDeque::new();
            let mut head = 0usize;
            let mut tail = 0usize;
            loop {
                // 窗口满时只能领取完成项，不创建或轮询新的来源拉取。
                while tail.wrapping_sub(head) == limit {
                    let (index, value) = pending.next().await.expect("full window has pending work")?;
                    $crate::task::ordered::deliver(index, value, &mut head, &mut ready, &mut accept);
                }
                // 保留同一次拉取 future；工作完成不能取消并重新执行有副作用的 next。
                let mut next = std::pin::pin!(pull());
                let item = loop {
                    $crate::task::select! {
                        biased;
                        result = &mut next => break result?,
                        Some(result) = pending.next(), if !pending.is_empty() => {
                            let (index, value) = result?;
                            $crate::task::ordered::deliver(index, value, &mut head, &mut ready, &mut accept);
                        }
                    }
                };
                let Some(item) = item else { break };
                let index = tail;
                tail = tail.wrapping_add(1);
                let future = work(item);
                pending.push(future.map_ok(move |value| (index, value)));
            }
            while let Some(result) = pending.next().await {
                let (index, value) = result?;
                $crate::task::ordered::deliver(index, value, &mut head, &mut ready, &mut accept);
            }
            Ok::<(), $error>(())
        }
    };
}

pub fn deliver<T>(
    index: usize,
    value: T,
    head: &mut usize,
    ready: &mut VecDeque<Option<T>>,
    accept: &mut impl FnMut(T),
) {
    // 只有乱序完成的值进入缓冲；顺序完成直接交付，避免每项入队再出队。
    if index != *head {
        let offset = index.wrapping_sub(*head).wrapping_sub(1);
        if ready.len() <= offset {
            ready.resize_with(offset + 1, || None);
        }
        ready[offset] = Some(value);
        return;
    }
    *head = head.wrapping_add(1);
    accept(value);
    while let Some(value) = ready.pop_front() {
        let Some(value) = value else { break };
        *head = head.wrapping_add(1);
        accept(value);
    }
}
