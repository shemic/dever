use super::*;
use futures_util::FutureExt;
use std::{
    panic::AssertUnwindSafe,
    sync::atomic::{AtomicUsize, Ordering},
};
use tokio::sync::Notify;

#[test]
fn ordered_limits_pending_plus_buffered_results_and_preserves_input_order() {
    task::execute(true, async {
        let pulled = AtomicUsize::new(0);
        let accepted = AtomicUsize::new(0);
        let completed = Notify::new();
        let release = Notify::new();
        let mut output = Vec::new();
        let run = dever_runtime::ordered_loop!(
            (),
            3,
            async || {
                let next = pulled.fetch_add(1, Ordering::SeqCst);
                assert!(next - accepted.load(Ordering::SeqCst) < 3);
                Ok::<_, ()>((next < 20).then_some(next))
            },
            async |value| {
                if value == 0 {
                    release.notified().await;
                }
                if value == 2 {
                    completed.notify_one();
                }
                Ok(value)
            },
            |value| {
                output.push(value);
                accepted.fetch_add(1, Ordering::SeqCst);
            },
        );
        let verify = async {
            completed.notified().await;
            tokio::task::yield_now().await;
            assert_eq!(pulled.load(Ordering::SeqCst), 3);
            assert_eq!(accepted.load(Ordering::SeqCst), 0);
            release.notify_one();
        };
        let (result, ()) = tokio::join!(run, verify);
        result.unwrap();
        assert_eq!(output, (0..20).collect::<Vec<_>>());
    })
    .unwrap();
}

struct Released<'a>(&'a Cell<usize>);
impl Drop for Released<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get() + 1);
    }
}

#[test]
fn ordered_observes_later_failure_without_waiting_for_the_first_item() {
    task::execute(true, async {
        let released = Cell::new(0);
        let mut pulled = 0;
        let result = dever_runtime::ordered_loop!(
            &str,
            2,
            async || {
                let item = pulled;
                pulled += 1;
                Ok::<_, &str>(Some(item))
            },
            async |item| {
                let _owned = Released(&released);
                if item == 0 {
                    std::future::pending::<()>().await;
                }
                Err::<(), _>("second failed")
            },
            |_| panic!("failed work cannot deliver success"),
        )
        .await;
        assert_eq!(result, Err("second failed"));
        assert_eq!(pulled, 2);
        assert_eq!(released.get(), 2);
    })
    .unwrap();
}

#[test]
fn ordered_keeps_one_pending_pull_while_other_work_completes() {
    task::execute(true, async {
        let calls = Cell::new(0);
        let pulled = Notify::new();
        let release = Notify::new();
        let mut out = Vec::new();
        let run = dever_runtime::ordered_loop!(
            (),
            3,
            async || {
                let call = calls.get();
                calls.set(call + 1);
                if call == 2 {
                    pulled.notify_one();
                    release.notified().await;
                }
                Ok::<_, ()>((call < 3).then_some(call))
            },
            async |item| {
                tokio::task::yield_now().await;
                Ok(item)
            },
            |item| out.push(item),
        );
        let verify = async {
            pulled.notified().await;
            for _ in 0..3 {
                tokio::task::yield_now().await;
            }
            assert_eq!(calls.get(), 3);
            release.notify_one();
        };
        let (result, ()) = tokio::join!(run, verify);
        result.unwrap();
        assert_eq!(out, [0, 1, 2]);
        assert_eq!(calls.get(), 4);
    })
    .unwrap();
}

#[test]
fn ordered_source_failure_fault_and_cancellation_release_pending_work() {
    task::execute(true, async {
        for fault in [false, true] {
            let released = Cell::new(0);
            let mut pulled = false;
            let work = dever_runtime::ordered_loop!(
                &str,
                2,
                async || {
                    if pulled {
                        if fault {
                            std::panic::panic_any(71u32);
                        }
                        return Err("source failed");
                    }
                    pulled = true;
                    Ok(Some(Released(&released)))
                },
                async |owned| {
                    let _owned = owned;
                    std::future::pending::<Result<(), &str>>().await
                },
                |_| (),
            );
            let result = AssertUnwindSafe(work).catch_unwind().await;
            if fault {
                assert_eq!(*result.unwrap_err().downcast::<u32>().unwrap(), 71);
            } else {
                assert_eq!(result.unwrap(), Err("source failed"));
            }
            assert_eq!(released.get(), 1);
        }
        let released = Cell::new(0);
        {
            let mut work = pin!(dever_runtime::ordered_loop!(
                (),
                2,
                async || Ok::<_, ()>(Some(())),
                async |()| {
                    let _owned = Released(&released);
                    std::future::pending::<Result<(), ()>>().await
                },
                |_| ()
            ));
            poll_fn(|cx| {
                assert!(work.as_mut().poll(cx).is_pending());
                Poll::Ready(())
            })
            .await;
        }
        assert_eq!(released.get(), 2);
    })
    .unwrap();
}

#[test]
fn ordered_delivery_keeps_gaps_and_wrapping_sequence_numbers() {
    for initial in [0usize, usize::MAX - 1] {
        for order in [[0, 1, 2, 3], [3, 2, 1, 0], [2, 0, 3, 1], [1, 0, 3, 2]] {
            let mut head = initial;
            let mut ready = std::collections::VecDeque::new();
            let mut output = Vec::new();
            for offset in order {
                dever_runtime::task::ordered::deliver(
                    initial.wrapping_add(offset),
                    offset,
                    &mut head,
                    &mut ready,
                    &mut |value| output.push(value),
                );
            }
            assert_eq!(output, [0, 1, 2, 3]);
            assert_eq!(head, initial.wrapping_add(4));
            assert!(ready.is_empty());
        }
    }
}
