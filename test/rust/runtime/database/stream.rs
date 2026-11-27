use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

const ROWS: Sql = Sql::same(
    "WITH RECURSIVE items(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM items WHERE n<10000) SELECT n FROM items",
);

#[test]
fn sqlite_stream_has_bounded_read_ahead_and_releases_its_only_connection() {
    let file = File::new("stream-close");
    task::run(false, 16, async |scope| {
        let database = Database::sqlite(&file.0, true, options(), None).await?;
        let mut context = Context::default();
        let count = Arc::new(AtomicUsize::new(0));
        let observed = count.clone();
        let rows = context
            .stream(scope, &database, ROWS, vec![], move |row| {
                observed.fetch_add(1, Ordering::SeqCst);
                row.get::<i64>(0)
            })
            .await?;
        assert_eq!(rows.next().await?, Some(1));
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert!(
            count.load(Ordering::SeqCst) <= 3,
            "query was collected instead of streamed"
        );
        let alias = rows.clone();
        rows.close();
        assert_eq!(alias.next().await?, None);
        let mut executor = database.acquire().await?;
        assert_eq!(
            executor
                .query(scope, Sql::same("SELECT 7"), vec![], |row| row
                    .get::<i64>(0))
                .await?,
            [7]
        );
        Ok::<_, Error>(())
    })
    .unwrap()
    .unwrap();
}

#[test]
fn sqlite_stream_delivers_decode_error_once_and_rejects_transaction_escape() {
    let file = File::new("stream-errors");
    task::run(false, 16, async |scope| {
        let database = Database::sqlite(&file.0, true, options(), None).await?;
        let mut context = Context::default();
        let rows = context
            .stream(
                scope,
                &database,
                Sql::same("SELECT 1 UNION ALL SELECT 2"),
                vec![],
                |row| {
                    let value = row.get::<i64>(0)?;
                    if value == 2 {
                        return Err(Error::new(Kind::InvalidData, "invalid row"));
                    }
                    Ok(value)
                },
            )
            .await?;
        assert_eq!(rows.next().await?, Some(1));
        let error = rows.next().await.unwrap_err();
        assert_eq!(error.kind, Kind::InvalidData);
        assert_eq!(error.message, "invalid row");
        assert_eq!(rows.next().await?, None);
        let owner = context.enter();
        assert_eq!(
            context
                .stream(scope, &database, ROWS, vec![], |row| row.get::<i64>(0))
                .await
                .unwrap_err()
                .kind,
            Kind::Database
        );
        context.finish(scope, owner, false).await?;
        Ok::<_, Error>(())
    })
    .unwrap()
    .unwrap();
}

#[test]
fn cancelling_a_scope_unblocks_a_database_producer_with_a_live_stream_alias() {
    let file = File::new("stream-scope");
    task::run(false, 16, async |scope| {
        let database = Database::sqlite(&file.0, true, options(), None).await?;
        let worker = scope.spawn(move |scope| async move {
            let rows = Context::default()
                .stream(&scope, &database, ROWS, vec![], |row| row.get::<i64>(0))
                .await?;
            assert_eq!(rows.next().await?, Some(1));
            tokio::time::sleep(Duration::from_millis(10)).await;
            Ok::<_, Error>(rows)
        })?;
        let rows = tokio::time::timeout(Duration::from_secs(1), worker)
            .await
            .unwrap()??;
        loop {
            match rows.next().await {
                Ok(Some(_)) => {}
                Err(error) => {
                    assert_eq!(error.kind, Kind::Cancelled);
                    break;
                }
                Ok(None) => panic!("cancellation was hidden as successful EOF"),
            }
        }
        assert_eq!(rows.next().await?, None);
        Ok::<_, Error>(())
    })
    .unwrap()
    .unwrap();
}
