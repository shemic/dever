use super::*;
use auth::{Access, Role, schema};

#[test]
fn authorization_requires_a_live_catalog_entry_even_for_owner_and_a_separate_catalog() {
    let file = File::new("authorization-catalog");
    let other = File::new("authorization-roles");
    task::run(false, 16, async |scope| {
        let catalog = Database::sqlite(&file.0, true, options(), None).await?;
        let roles = Database::sqlite(&other.0, true, options(), None).await?;
        for database in [&catalog, &roles] {
            database.acquire().await?.migrate_group(scope,
                schema::CATALOG.into_iter().chain(schema::ROLES)
                    .map(|(name, sql)| (name, sql, None)).collect(),
            ).await?;
            auth::initialize_owner(scope, database, "admin", 7).await?;
        }
        catalog.acquire().await?.execute(scope, Sql::same(
            "INSERT INTO _dever_permission VALUES ('content.article.admin.read','admin','content','article','read',TRUE,'GET','http')",
        ), vec![]).await?;
        let identity = verified("admin", 7, None).await;
        for database in [&catalog, &roles] {
            let mut context = Context::default();
            let mut access = Access::global(&identity, database, &mut context)?;
            access.authorize(scope, &catalog, "content.article.admin.read").await?;
            assert!(matches!(access.authorize(scope, &catalog, "missing").await, Err(Error::Forbidden)));
        }
        catalog.acquire().await?.execute(scope, Sql::same(
            "UPDATE _dever_permission SET active=FALSE",
        ), vec![]).await?;
        for database in [&catalog, &roles] {
            let mut context = Context::default();
            assert!(matches!(
                Access::global(&identity, database, &mut context)?.authorize(
                    scope, &catalog, "content.article.admin.read",
                ).await,
                Err(Error::Forbidden)
            ));
        }
        Ok::<_, Error>(())
    }).unwrap().unwrap();
}

#[test]
#[ignore = "explicit release performance probe; real SQLite authorization, fixed rounds"]
fn authorization_cost() {
    let file = File::new("authorization-cost");
    let other = File::new("authorization-cost-catalog");
    task::run(false, 16, async |scope| {
        let database = Database::sqlite(&file.0, true, options(), None).await?;
        let separate = Database::sqlite(&other.0, true, options(), None).await?;
        for database in [&database, &separate] {
            database.acquire().await?.migrate_group(scope,
                schema::CATALOG.into_iter().chain(schema::ROLES)
                    .map(|(name, sql)| (name, sql, None)).collect(),
            ).await?;
            database.acquire().await?.execute(scope, Sql::same(
                "INSERT INTO _dever_permission VALUES ('content.article.admin.read','admin','content','article','read',TRUE,'GET','http')",
            ), vec![]).await?;
        }
        auth::initialize_owner(scope, &database, "admin", 7).await?;
        let owner = verified("admin", 7, None).await;
        let visitor = verified("admin", 8, None).await;
        println!("case,sample,iterations,elapsed_ns,allowed");
        for (name, catalog) in [("same", &database), ("separate", &separate)] {
            for (identity, expected) in [(&owner, true), (&visitor, false)] {
                let mut context = Context::default();
                let mut access = Access::global(identity, &database, &mut context)?;
                for sample in -1..7 {
                    let started = std::time::Instant::now();
                    let mut allowed = 0;
                    for _ in 0..256 {
                        let result = access.authorize(scope, catalog, "content.article.admin.read").await;
                        match result {
                            Ok(()) => { assert!(expected); allowed += 1; }
                            Err(Error::Forbidden) => assert!(!expected),
                            Err(error) => return Err(error),
                        }
                    }
                    println!("{name}_{expected},{sample},256,{},{}", started.elapsed().as_nanos(), allowed);
                }
            }
        }
        Ok::<_, Error>(())
    }).unwrap().unwrap();
}

#[test]
fn exact_permissions_live_role_changes_and_site_isolation_use_one_connection() {
    let file = File::new("authorization");
    task::run(true, 16,async |scope| {
        let database=Database::sqlite(&file.0,true,options(), None).await?;
        database.acquire().await?.migrate_group(scope,schema::CATALOG.into_iter().chain(schema::ROLES).map(|(name,sql)|(name,sql,None)).collect()).await?;
        database.acquire().await?.execute(scope,Sql::same("INSERT INTO _dever_permission VALUES ('content.article.admin.read','admin','content','article','read',TRUE,'GET','http')"), vec![]).await?;
        auth::initialize_owner(scope,&database,"admin",99).await?;
        auth::initialize_owner(scope,&database,"admin",99).await?;
        let owner_identity=verified("admin",99,None).await;
        let mut owner_context=Context::default();
        Access::global(&owner_identity,&database,&mut owner_context)?.authorize(scope,&database,"content.article.admin.read").await?;
        drop(owner_context);
        let identity=verified("admin",7,None).await;
        let mut context=Context::default();
        let mut access=Access::global(&identity,&database,&mut context)?;
        assert!(matches!(access.authorize(scope,&database,"content.article.admin.read").await,Err(Error::Forbidden)));
        access.save_role(scope,&database,Role { id: "reader".into(),name:"Reader".into(),all_permissions:false,permissions:vec!["content.article.admin.read".into()] }).await?;
        access.grant_role(scope,7,"reader").await?;
        access.authorize(scope,&database,"content.article.admin.read").await?;
        assert!(matches!(access.authorize(scope,&database,"content.article.admin.write").await,Err(Error::Forbidden)));
        assert_eq!(access.current_permissions(scope,&database).await?,["content.article.admin.read"]);
        let roles=access.roles(scope,auth::Selector::User(7)).await?;
        assert_eq!(roles.len(),1);assert_eq!(roles[0].role.id,"reader");
        assert_eq!(roles[0].role.permissions,["content.article.admin.read"]);
        access.revoke_role(scope,7,"reader").await?;
        access.revoke_role(scope,7,"reader").await?;
        assert!(matches!(access.authorize(scope,&database,"content.article.admin.read").await,Err(Error::Forbidden)));
        access.grant_role(scope,7,"reader").await?;
        access.disable_role(scope,"reader").await?;
        access.grant_role(scope,8,"reader").await?;
        assert!(!access.roles(scope,auth::Selector::User(8)).await?[0].enabled);
        assert!(matches!(access.authorize(scope,&database,"content.article.admin.read").await,Err(Error::Forbidden)));
        assert!(matches!(access.disable_role(scope,"owner").await,Err(Error::Forbidden)));
        assert!(matches!(access.revoke_role(scope,99,"owner").await,Err(Error::Forbidden)));
        assert!(matches!(access.save_role(scope,&database,Role { id:"owner".into(),name:"changed".into(),all_permissions:false,permissions:vec![] }).await,Err(Error::Forbidden)));
        access.remove_role(scope,"reader").await?;
        assert!(matches!(access.remove_role(scope,"reader").await,Err(Error::NotFound)));
        assert!(matches!(access.disable_role(scope,"missing").await,Err(Error::NotFound)));
        assert!(matches!(access.grant_role(scope,7,"missing").await,Err(Error::NotFound)));
        assert!(matches!(access.revoke_role(scope,7,"missing").await,Err(Error::NotFound)));
        assert!(access.roles(scope,auth::Selector::User(7)).await?.is_empty());
        assert!(matches!(access.remove_role(scope,"owner").await,Err(Error::Forbidden)));
        drop(context);
        let other=verified("public",99,None).await;
        let mut context=Context::default();
        let mut access=Access::global(&other,&database,&mut context)?;
        assert!(matches!(access.authorize(scope,&database,"content.article.admin.read").await,Err(Error::Forbidden)));
        Ok::<_,Error>(())
    }).unwrap().unwrap();
}

#[test]
fn owner_initialization_does_not_overwrite_a_business_role_or_grant_invalid_users() {
    let file = File::new("owner-initialization");
    task::run(true, 16, async |scope| {
        let database = Database::sqlite(&file.0, true, options(), None).await?;
        database
            .acquire()
            .await?
            .migrate_group(
                scope,
                schema::ROLES
                    .into_iter()
                    .map(|(name, sql)| (name, sql, None))
                    .collect(),
            )
            .await?;
        database.acquire().await?.execute(scope, Sql::same(
            "INSERT INTO _dever_role VALUES ('admin','owner','Business role',FALSE,TRUE,FALSE)"
        ), vec![]).await?;
        assert!(matches!(
            auth::initialize_owner(scope, &database, "admin", 7).await,
            Err(Error::Conflict)
        ));
        assert!(matches!(
            auth::initialize_owner(scope, &database, "front", 0).await,
            Err(Error::Invalid)
        ));
        let mut executor = database.acquire().await?;
        let roles = executor
            .query(
                scope,
                Sql::same("SELECT name,protected FROM _dever_role"),
                vec![],
                |row| Ok((row.get::<String>(0)?, row.get::<bool>(1)?)),
            )
            .await?;
        assert_eq!(roles, [("Business role".into(), false)]);
        let members = executor
            .query(
                scope,
                Sql::same("SELECT count(*) FROM _dever_user_role"),
                vec![],
                |row| row.get::<i64>(0),
            )
            .await?;
        assert_eq!(members, [0]);
        Ok::<_, Error>(())
    })
    .unwrap()
    .unwrap();
}
