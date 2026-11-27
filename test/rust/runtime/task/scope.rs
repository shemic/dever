//! 真正派生 Tokio 任务，检查领取、取消、后代清理和原始故障身份。
use dever_runtime::{
    task::{self, Error, RunError},
    value::{FaultInfo, fault},
};
use std::{
    future::{Future, pending, poll_fn},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    task::Poll,
    time::{Duration, Instant},
};

struct Released(Arc<AtomicUsize>);
impl Drop for Released {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

async fn started(flag: &AtomicBool) {
    let begin = Instant::now();
    while !flag.load(Ordering::SeqCst) {
        assert!(
            begin.elapsed() < Duration::from_secs(5),
            "task did not start"
        );
        task::sleep(1).await.unwrap();
    }
}

static CHILD: FaultInfo = FaultInfo {
    message: "child arithmetic fault",
    source: "worker.dever",
    line: 4,
    column: 7,
};
static PARENT: FaultInfo = FaultInfo {
    message: "parent arithmetic fault",
    source: "app.dever",
    line: 8,
    column: 2,
};

#[test]
fn scope_bounds_admission_reuses_capacity_and_moves_results() {
    for capacity in [0, 65537] {
        let called = AtomicBool::new(false);
        let result = task::run(true, capacity, async |_| {
            called.store(true, Ordering::SeqCst);
            Ok::<_, ()>(())
        });
        assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
        assert!(!called.load(Ordering::SeqCst));
    }
    let released = Arc::new(AtomicUsize::new(0));
    task::run(true, 1, async |scope| {
        let value = Released(released.clone());
        let first = scope
            .spawn_leaf(async move {
                let _value = value;
                pending::<()>().await
            })
            .unwrap();
        let rejected = Released(released.clone());
        let second = scope.spawn_leaf(async move {
            drop(rejected);
        });
        assert!(matches!(second, Err(Error::Capacity)));
        assert_eq!(released.load(Ordering::SeqCst), 1);
        assert_eq!(first.stop().await, Ok(None));
        assert_eq!(released.load(Ordering::SeqCst), 2);
        let text = "owned result".repeat(1000);
        let pointer = text.as_ptr();
        let result = scope
            .spawn_leaf(async move { text })
            .unwrap()
            .wait()
            .await
            .unwrap();
        assert_eq!(result.as_ptr(), pointer);
        Ok::<_, ()>(())
    })
    .unwrap()
    .unwrap();
}

#[test]
fn stop_preserves_already_completed_business_failure() {
    task::run(true, 1, async |scope| {
        let finished = Arc::new(AtomicBool::new(false));
        let flag = finished.clone();
        let task = scope
            .spawn_leaf(async move {
                flag.store(true, Ordering::SeqCst);
                Err::<i64, _>("business rejected")
            })
            .unwrap();
        started(&finished).await;
        assert_eq!(task.stop().await, Ok(Some(Err("business rejected"))));
        Ok::<_, ()>(())
    })
    .unwrap()
    .unwrap();
}

#[test]
fn stopping_parent_waits_for_real_descendant_destruction() {
    let released = Arc::new(AtomicUsize::new(0));
    let began = Arc::new(AtomicBool::new(false));
    task::run(true, 2, async |scope| {
        let value = Released(released.clone());
        let flag = began.clone();
        let parent = scope
            .spawn(async move |child| {
                let task = child
                    .spawn_leaf(async move {
                        let _value = value;
                        flag.store(true, Ordering::SeqCst);
                        pending::<()>().await;
                    })
                    .unwrap();
                task.wait().await.unwrap();
            })
            .unwrap();
        started(&began).await;
        assert_eq!(released.load(Ordering::SeqCst), 0);
        assert!(matches!(scope.spawn_leaf(async {}), Err(Error::Capacity)));
        assert_eq!(parent.stop().await, Ok(None));
        assert_eq!(released.load(Ordering::SeqCst), 1);
        Ok::<_, ()>(())
    })
    .unwrap()
    .unwrap();
}

#[test]
fn stop_requests_cancellation_on_first_poll_not_construction() {
    task::run(true, 1, async |scope| {
        let began = Arc::new(AtomicBool::new(false));
        let flag = began.clone();
        let task = scope
            .spawn_leaf(async move {
                flag.store(true, Ordering::SeqCst);
                42
            })
            .unwrap();
        let stopping = task.stop();
        started(&began).await;
        assert_eq!(stopping.await, Ok(Some(42)));
        Ok::<_, ()>(())
    })
    .unwrap()
    .unwrap();
}

#[test]
fn dropping_wait_or_stop_and_entry_fault_drain_pending_tasks() {
    for (panic_at_entry, stop) in [(false, false), (true, false), (false, true), (true, true)] {
        let released = Arc::new(AtomicUsize::new(0));
        let began = Arc::new(AtomicBool::new(false));
        let result = task::run::<(), ()>(true, 2, async |scope| {
            let value = Released(released.clone());
            let flag = began.clone();
            let task = scope
                .spawn_leaf(async move {
                    let _value = value;
                    flag.store(true, Ordering::SeqCst);
                    pending::<()>().await;
                })
                .unwrap();
            started(&began).await;
            let mut waiting = Box::pin(async move {
                if stop {
                    task.stop().await.unwrap();
                } else {
                    task.wait().await.unwrap();
                }
            });
            poll_fn(|context| {
                assert!(waiting.as_mut().poll(context).is_pending());
                Poll::Ready(())
            })
            .await;
            if panic_at_entry {
                fault(&PARENT);
            }
            drop(waiting);
            Ok(())
        })
        .unwrap();
        assert_eq!(released.load(Ordering::SeqCst), 1);
        if panic_at_entry {
            let RunError::Fault {
                primary,
                additional,
            } = result.unwrap_err()
            else {
                panic!("expected entry fault");
            };
            assert!(std::ptr::eq(
                *primary.downcast_ref::<&'static FaultInfo>().unwrap(),
                &PARENT
            ));
            assert!(additional.is_empty());
        } else {
            result.unwrap();
        }
    }
}

#[test]
fn awaited_fault_keeps_source_identity_without_duplicate_reports() {
    let result = task::run::<(), ()>(true, 2, async |scope| {
        let task = scope
            .spawn(async |child| {
                let task = child
                    .spawn_leaf(async {
                        fault(&CHILD);
                    })
                    .unwrap();
                task.wait().await.unwrap();
            })
            .unwrap();
        task.wait().await.unwrap();
        Ok(())
    })
    .unwrap();
    let RunError::Fault {
        primary,
        additional,
    } = result.unwrap_err()
    else {
        panic!("expected task fault");
    };
    assert!(std::ptr::eq(
        *primary.downcast_ref::<&'static FaultInfo>().unwrap(),
        &CHILD
    ));
    assert!(additional.is_empty());
}

#[test]
fn unclaimed_faults_are_reported_without_overwriting_the_primary_error() {
    for business_failure in [false, true] {
        let began = Arc::new(AtomicBool::new(false));
        let result = task::run(true, 1, async |scope| {
            let flag = began.clone();
            let task = scope
                .spawn_leaf(async move {
                    flag.store(true, Ordering::SeqCst);
                    fault(&CHILD);
                })
                .unwrap();
            started(&began).await;
            drop(task);
            if business_failure {
                Err("primary business failure")
            } else {
                Ok(())
            }
        })
        .unwrap();
        let payload = match result.unwrap_err() {
            RunError::Business {
                error,
                mut additional,
            } => {
                assert!(business_failure);
                assert_eq!(error, "primary business failure");
                assert_eq!(additional.len(), 1);
                additional.remove(0)
            }
            RunError::Fault {
                primary,
                additional,
            } => {
                assert!(!business_failure);
                assert!(additional.is_empty());
                primary
            }
        };
        assert!(std::ptr::eq(
            *payload.downcast_ref::<&'static FaultInfo>().unwrap(),
            &CHILD
        ));
    }
}

#[test]
fn cancelling_before_first_poll_does_not_start_scoped_work() {
    let began = Arc::new(AtomicBool::new(false));
    task::run(true, 1, async |scope| {
        let flag = began.clone();
        let task = scope
            .spawn(async move |_| {
                flag.store(true, Ordering::SeqCst);
            })
            .unwrap();
        assert_eq!(task.stop().await, Ok(None));
        assert!(!began.load(Ordering::SeqCst));
        Ok::<_, ()>(())
    })
    .unwrap()
    .unwrap();
}

#[test]
fn unclaimed_outputs_and_faults_are_released_before_entry_returns() {
    let released = Arc::new(AtomicUsize::new(0));
    let began = Arc::new(AtomicBool::new(false));
    let result = task::run::<(), ()>(true, 2, async |scope| {
        let value = Released(released.clone());
        let flag = began.clone();
        let output = scope
            .spawn_leaf(async move {
                flag.store(true, Ordering::SeqCst);
                value
            })
            .unwrap();
        started(&began).await;
        began.store(false, Ordering::SeqCst);
        let flag = began.clone();
        let failed = scope
            .spawn_leaf(async move {
                flag.store(true, Ordering::SeqCst);
                fault(&CHILD);
            })
            .unwrap();
        started(&began).await;
        drop((output, failed));
        fault(&PARENT);
    })
    .unwrap();
    assert_eq!(released.load(Ordering::SeqCst), 1);
    let RunError::Fault {
        primary,
        additional,
    } = result.unwrap_err()
    else {
        panic!("expected entry fault");
    };
    assert!(std::ptr::eq(
        *primary.downcast_ref::<&'static FaultInfo>().unwrap(),
        &PARENT
    ));
    assert_eq!(additional.len(), 1);
    assert!(std::ptr::eq(
        *additional[0].downcast_ref::<&'static FaultInfo>().unwrap(),
        &CHILD
    ));
}

#[test]
fn abandoned_parent_collects_its_own_fault_and_the_child_fault_once() {
    let result = task::run::<(), ()>(true, 2, async |scope| {
        let parent_began = Arc::new(AtomicBool::new(false));
        let flag = parent_began.clone();
        let parent = scope
            .spawn(async move |child| {
                let child_began = Arc::new(AtomicBool::new(false));
                let child_flag = child_began.clone();
                let task = child
                    .spawn_leaf(async move {
                        child_flag.store(true, Ordering::SeqCst);
                        fault(&CHILD);
                    })
                    .unwrap();
                started(&child_began).await;
                drop(task);
                flag.store(true, Ordering::SeqCst);
                fault(&PARENT);
            })
            .unwrap();
        started(&parent_began).await;
        drop(parent);
        Ok(())
    })
    .unwrap();
    let RunError::Fault {
        primary,
        mut additional,
    } = result.unwrap_err()
    else {
        panic!("expected abandoned task faults");
    };
    additional.push(primary);
    assert_eq!(additional.len(), 2);
    for expected in [&PARENT, &CHILD] {
        assert_eq!(
            additional
                .iter()
                .filter(|value| std::ptr::eq(
                    *value.downcast_ref::<&'static FaultInfo>().unwrap(),
                    expected,
                ))
                .count(),
            1
        );
    }
}
