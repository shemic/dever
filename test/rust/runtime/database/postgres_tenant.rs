use super::*;
use dever_runtime::auth::{
    self, Access, Namespace, Role, schema,
    tenant::{Backend, Directory},
};

const ARTICLE: Sql = Sql::same("CREATE TABLE article(id BIGINT PRIMARY KEY,title TEXT NOT NULL)");
static MODELS: [(&str, Sql); 5] = [
    schema::ROLES[0],
    schema::ROLES[1],
    schema::ROLES[2],
    schema::ROLES[3],
    ("article", ARTICLE),
];
fn namespace() -> Namespace {
    Namespace {
        component: "content",
        domain: "article",
    }
}

#[test]
#[ignore = "requires an isolated PostgreSQL database; run test/postgres.py"]
fn postgres_tenants_and_concurrent_capability_revocation_keep_isolation() {
    let url = std::env::var("DEVER_TEST_POSTGRES").expect("isolated PostgreSQL test connection");
    task::run(true, 32,async |scope| {
        let mut options=options();options.max_connections=4;options.io_timeout=Duration::from_secs(10);
        let control=Database::postgres(url.parse().unwrap(),None,options).await?;
        control.acquire().await?.migrate_group(scope,schema::CATALOG.into_iter().chain([("_dever_tenant_database",auth::tenant::CATALOG)]).map(|(name,sql)|(name,sql,None)).collect()).await?;
        let mut fixture=control.acquire().await?;
        fixture.execute(scope,Sql::same("INSERT INTO _dever_tenant_database VALUES (1,'ready','one'),(2,'ready','one'),(3,'ready','one')"),vec![]).await?;
        fixture.execute(scope,Sql::same("INSERT INTO _dever_tenant_component VALUES (1,'content',TRUE),(2,'content',TRUE)"),vec![]).await?;
        drop(fixture);
        let backend=Backend::Postgres {config:Box::new(url.parse().unwrap()),tls:None,prefix:"dever_tenant".into(),options};
        let Backend::Postgres {config,..}=&backend else {unreachable!()};
        for (name,title) in [("dever_tenant_1","one"),("dever_tenant_2","two")] {
            control.acquire().await?.execute(scope,Sql::same(if name=="dever_tenant_1" {"CREATE DATABASE dever_tenant_1"} else {"CREATE DATABASE dever_tenant_2"}),vec![]).await?;
            let mut config=config.as_ref().clone();config.dbname(name);
            let database=Database::postgres(config,None,options).await?;
            database.acquire().await?.migrate_group(scope,MODELS.into_iter().map(|(name,sql)|(name,sql,None)).collect()).await?;
            database.acquire().await?.execute(scope,Sql::same("INSERT INTO article VALUES (1,$1)"),vec![Parameter::Text(title.into())]).await?;
        }
        let directory=Directory::new(control.clone(),backend,"one".into(),&MODELS,(2,Duration::from_secs(60)))?;
        let identity=crate::auth::verified("admin",7,Some(1)).await;
        let second=crate::auth::verified("admin",7,Some(2)).await;
        let selected=directory.select(scope,&identity).await?;
        let other=directory.select(scope,&second).await?;
        for (selection,title) in [(&selected,"one"),(&other,"two")] {
            assert_eq!(selection.database().acquire().await?.query(scope,Sql::same("SELECT title FROM article WHERE id=1"),vec![],|row|row.get::<String>(0)).await?,[title]);
        }
        let resource=dever_runtime::value::uuid::Uuid::parse("00000000-0000-0000-0000-00000000002a").unwrap();
        let mut context=Context::default();
        let key=Access::tenant(&identity,&selected,&mut context)?.register_capability(scope,&control,namespace(),resource).await?;
        let owner=context.enter();
        {
            let mut access=Access::tenant(&identity,&selected,&mut context)?;
            access.save_role(scope,&control,Role {id:"reader".into(),name:"Reader".into(),all_permissions:false,permissions:vec![key.clone()]}).await?;
            access.grant_role(scope,7,"reader").await?;
        }
        let mut revoke_context=Context::default();
        let mut revoke_access=Access::tenant(&identity,&selected,&mut revoke_context)?;
        let mut revoke=Box::pin(revoke_access.remove_capability(scope,&control,namespace(),resource));
        // 赋权事务仍持有 capability 行锁；撤销必须等到这次真实提交之后再清 grants。
        assert!(tokio::time::timeout(Duration::from_millis(30),&mut revoke).await.is_err());
        context.finish(scope,owner,true).await?;
        revoke.await?;
        let mut access=Access::tenant(&identity,&selected,&mut context)?;
        access.register_capability(scope,&control,namespace(),resource).await?;
        assert!(matches!(access.authorize(scope,&control,&key).await,Err(auth::Error::Forbidden)));
        let mut other_context=Context::default();
        assert!(matches!(Access::tenant(&second,&other,&mut other_context)?.authorize(scope,&control,&key).await,Err(auth::Error::Forbidden)));
        control.acquire().await?.execute(scope,Sql::same("UPDATE _dever_tenant_database SET state='disabled' WHERE id=2"),vec![]).await?;
        assert!(matches!(directory.select(scope,&second).await,Err(auth::Error::Forbidden)));
        drop(other_context);drop(other);drop(revoke_context);drop(context);drop(selected);
        let missing=crate::auth::verified("admin",7,Some(3)).await;
        assert!(matches!(directory.select(scope,&missing).await,Err(auth::Error::Database(error)) if error.kind==Kind::Connection));
        Ok::<_,auth::Error>(())
    }).unwrap().unwrap();
}
