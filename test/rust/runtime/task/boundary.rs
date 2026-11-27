use dever_runtime::{
    task::{self, RunError},
    value::{FaultInfo, fault},
};
use std::{
    future::{Future, pending, poll_fn},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    task::Poll,
};
struct Released(Arc<AtomicUsize>);
impl Drop for Released {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}
static PARENT: FaultInfo = FaultInfo {
    message: "captured fault",
    source: "app.dever",
    line: 8,
    column: 2,
};

#[test]
fn captured_boundary_releases_tasks_before_continuing() {
    let released = Arc::new(AtomicUsize::new(0));
    task::run(true, 1, async |scope| {
        for expected in 1..=2 {
            let result = scope
                .within(async |child| {
                    let held = Released(released.clone());
                    let _task = child
                        .spawn_leaf(async move {
                            let _held = held;
                            pending::<()>().await
                        })
                        .unwrap();
                    Err::<(), _>("business failure")
                })
                .await;
            assert_eq!(result, Err("business failure"));
            assert_eq!(released.load(Ordering::SeqCst), expected);
        }
        Ok::<_, ()>(())
    })
    .unwrap()
    .unwrap();
}

#[test]
fn cancelled_nested_boundary_transfers_cleanup_to_the_parent() {
    let released = Arc::new(AtomicUsize::new(0));
    task::run(true, 1, async |root| {
        root.within(async |parent| {
            let mut nested = Box::pin(parent.within(async |child| {
                let held = Released(released.clone());
                let _task = child
                    .spawn_leaf(async move {
                        let _held = held;
                        pending::<()>().await
                    })
                    .unwrap();
                pending::<()>().await;
            }));
            poll_fn(|cx| {
                assert!(nested.as_mut().poll(cx).is_pending());
                Poll::Ready(())
            })
            .await;
            drop(nested);
        })
        .await;
        assert_eq!(released.load(Ordering::SeqCst), 1);
        Ok::<_, ()>(())
    })
    .unwrap()
    .unwrap();
}

#[test]
fn captured_boundary_preserves_original_panic_and_cleans_descendants() {
    let released = Arc::new(AtomicUsize::new(0));
    let result = task::run::<(), ()>(true, 1, async |root| {
        root.within(async |child| {
            let held = Released(released.clone());
            let _task = child
                .spawn_leaf(async move {
                    let _held = held;
                    pending::<()>().await
                })
                .unwrap();
            fault(&PARENT);
        })
        .await;
        Ok(())
    })
    .unwrap();
    let RunError::Fault {
        primary,
        additional,
    } = result.unwrap_err()
    else {
        panic!("original fault required")
    };
    assert!(std::ptr::eq(
        *primary.downcast_ref::<&'static FaultInfo>().unwrap(),
        &PARENT
    ));
    assert!(additional.is_empty());
    assert_eq!(released.load(Ordering::SeqCst), 1);
}

#[test]
fn database_cleanup_failure_preserves_the_primary_business_error() {
    use dever_runtime::database::{Error, Kind};
    let result = task::run(true, 1, async |scope| {
        scope.record_cleanup(
            Error::new(Kind::Connection, "rollback failed")
                .caused_by(std::io::Error::other("driver failure")),
        );
        Err::<(), _>("original business failure")
    })
    .unwrap();
    let Err(RunError::Business { error, additional }) = result else {
        panic!("business error with cleanup")
    };
    assert_eq!(error, "original business failure");
    assert_eq!(additional.len(), 1);
    let cleanup = additional[0].downcast_ref::<Error>().unwrap();
    assert_eq!(cleanup.kind, Kind::Connection);
    assert_eq!(
        std::error::Error::source(cleanup).unwrap().to_string(),
        "driver failure"
    );
    let result = task::run(true, 1, async |scope| {
        scope.record_cleanup(Error::new(Kind::Connection, "rollback failed"));
        Ok::<_, ()>(())
    })
    .unwrap();
    assert!(matches!(result, Err(RunError::Fault { .. })));
}
