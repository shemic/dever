use super::*;
use auth::{Access, tenant::Directory};
use dever_runtime::database::Kind;
use std::time::Duration;

const ARTICLE: Sql = Sql::same("CREATE TABLE article(id INTEGER PRIMARY KEY,title TEXT NOT NULL)");
static MODELS: [(&str, Sql); 1] = [("article", ARTICLE)];

#[test]
fn tenant_selection_never_falls_back_and_does_not_evict_active_leases() {
    let control_file = File::new("tenant-control");
    let directory = control_file.0.with_extension("tenants");
    std::fs::create_dir(&directory).unwrap();
    let first = File(directory.join("1.sqlite"));
    let second = File(directory.join("2.sqlite"));
    task::run(true, 16,async |scope| {
        let control=Database::sqlite(&control_file.0,true,options(), None).await?;
        control.acquire().await?.schema(scope,"_dever_tenant_database",auth::tenant::CATALOG).await?;
        control.acquire().await?.execute(scope,Sql::same("INSERT INTO _dever_tenant_database VALUES (1,'ready','v1'),(2,'ready','v1'),(3,'ready','v1')"), vec![]).await?;
        for (file,title) in [(&first,"one"),(&second,"two")] {
            let database=Database::sqlite(&file.0,true,options(), None).await?;
            database.acquire().await?.schema(scope,"article",ARTICLE).await?;
            database.acquire().await?.execute(scope,Sql::same("INSERT INTO article VALUES (1,$1)"),vec![Parameter::Text(title.into())]).await?;
        }
        let config: dever_runtime::database::config::Config = serde_json::from_value(serde_json::json!({
            "type":"sqlite","path":control_file.0.file_name().unwrap().to_str().unwrap(),
            "tenant_directory":directory.file_name().unwrap().to_str().unwrap(),"cache_size_kib":512
        })).unwrap();
        let backend = config.tenant_backend(control_file.0.parent().unwrap(), scope, false, &[&config]).await?;
        let pools=Directory::new(control.clone(),backend,"v1".into(),&MODELS,(1,Duration::from_secs(60)))?;
        let user_one=verified("admin",7,Some(1)).await;
        let user_two=verified("admin",7,Some(2)).await;
        let selected=pools.select(scope,&user_one).await?;
        assert_eq!(selected.database().acquire().await?.query_one(scope, Sql::same("PRAGMA cache_size"), vec![], |row|row.get::<i64>(0)).await?, Some(-512));
        let mut context=Context::default();
        assert!(matches!(Access::tenant(&user_two,&selected,&mut context),Err(Error::Forbidden)));
        assert!(matches!(Access::global(&user_one,&control,&mut context),Err(Error::Forbidden)));
        let result=context.on(scope,selected.database()).await?.query(scope,Sql::same("SELECT title FROM article WHERE id=1"),vec![],|row|row.get::<String>(0)).await?;
        assert_eq!(result,["one"]);
        drop(selected);
        // Executor 自己持有池生命周期；调用方释放 Selection 不能让池被误判闲置。
        assert!(matches!(pools.select(scope,&user_two).await,Err(Error::Database(error)) if error.kind==Kind::PoolExhausted));
        drop(context);
        let selected=pools.select(scope,&user_two).await?;
        assert_eq!(selected.database().acquire().await?.query(scope,Sql::same("SELECT title FROM article WHERE id=1"),vec![],|row|row.get::<String>(0)).await?,["two"]);
        control.acquire().await?.execute(scope,Sql::same("UPDATE _dever_tenant_database SET state='disabled' WHERE id=2"), vec![]).await?;
        assert!(matches!(pools.select(scope,&user_two).await,Err(Error::Forbidden)));
        drop(selected);
        let missing=verified("admin",7,Some(3)).await;
        assert!(matches!(pools.select(scope,&missing).await,Err(Error::Database(error)) if error.kind==Kind::Connection));
        assert!(!directory.join("3.sqlite").exists());
        let database=Database::sqlite(&first.0,false,options(), None).await?;
        database.acquire().await?.execute(scope,Sql::same("CREATE INDEX manual_drift ON article(title)"), vec![]).await?;
        drop(database);
        assert!(matches!(pools.select(scope,&user_one).await,Err(Error::Database(error)) if error.kind==Kind::Migration));
        Ok::<_,Error>(())
    }).unwrap().unwrap();
    drop(first);
    drop(second);
    std::fs::remove_dir(directory).unwrap();
}
