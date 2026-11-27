//! 内部表逐表记录结构指纹，由启动准备在同一迁移组中建立。
use crate::database::Sql;
pub const PERMISSION: Sql = Sql {
    sqlite: "CREATE TABLE _dever_permission(key TEXT PRIMARY KEY,site TEXT NOT NULL,component TEXT NOT NULL,domain TEXT NOT NULL,action TEXT NOT NULL,active BOOLEAN NOT NULL CHECK(active IN (0,1)),method TEXT NOT NULL,kind TEXT NOT NULL)",
    postgres: "CREATE TABLE _dever_permission(key TEXT PRIMARY KEY,site TEXT NOT NULL,component TEXT NOT NULL,domain TEXT NOT NULL,action TEXT NOT NULL,active BOOLEAN NOT NULL,method TEXT NOT NULL,kind TEXT NOT NULL)",
};
pub const COMPONENT: Sql = Sql {
    sqlite: "CREATE TABLE _dever_tenant_component(tenant INTEGER NOT NULL,component TEXT NOT NULL,enabled BOOLEAN NOT NULL CHECK(enabled IN (0,1)),PRIMARY KEY(tenant,component))",
    postgres: "CREATE TABLE _dever_tenant_component(tenant BIGINT NOT NULL,component TEXT NOT NULL,enabled BOOLEAN NOT NULL,PRIMARY KEY(tenant,component))",
};
pub const ROLE: Sql = Sql {
    sqlite: "CREATE TABLE _dever_role(site TEXT NOT NULL,id TEXT NOT NULL,name TEXT NOT NULL,all_permissions BOOLEAN NOT NULL CHECK(all_permissions IN (0,1)),enabled BOOLEAN NOT NULL CHECK(enabled IN (0,1)),protected BOOLEAN NOT NULL CHECK(protected IN (0,1)),PRIMARY KEY(site,id))",
    postgres: "CREATE TABLE _dever_role(site TEXT NOT NULL,id TEXT NOT NULL,name TEXT NOT NULL,all_permissions BOOLEAN NOT NULL,enabled BOOLEAN NOT NULL,protected BOOLEAN NOT NULL,PRIMARY KEY(site,id))",
};
pub const GRANT: Sql = Sql::same(
    "CREATE TABLE _dever_role_permission(site TEXT NOT NULL,role_id TEXT NOT NULL,permission_key TEXT NOT NULL,PRIMARY KEY(site,role_id,permission_key),FOREIGN KEY(site,role_id) REFERENCES _dever_role(site,id) ON DELETE CASCADE)",
);
pub const MEMBER: Sql = Sql {
    sqlite: "CREATE TABLE _dever_user_role(site TEXT NOT NULL,user_id INTEGER NOT NULL CHECK(user_id>0),role_id TEXT NOT NULL,PRIMARY KEY(site,user_id,role_id),FOREIGN KEY(site,role_id) REFERENCES _dever_role(site,id) ON DELETE CASCADE)",
    postgres: "CREATE TABLE _dever_user_role(site TEXT NOT NULL,user_id BIGINT NOT NULL CHECK(user_id>0),role_id TEXT NOT NULL,PRIMARY KEY(site,user_id,role_id),FOREIGN KEY(site,role_id) REFERENCES _dever_role(site,id) ON DELETE CASCADE)",
};
pub const CATALOG: [(&str, Sql); 2] = [
    ("_dever_permission", PERMISSION),
    ("_dever_tenant_component", COMPONENT),
];
pub const CAPABILITY: Sql = Sql {
    sqlite: "CREATE TABLE _dever_auth_capability(key TEXT PRIMARY KEY,component TEXT NOT NULL,domain TEXT NOT NULL,site TEXT NOT NULL,action TEXT NOT NULL,active BOOLEAN NOT NULL CHECK(active IN (0,1))); CREATE INDEX _dever_auth_capability_site ON _dever_auth_capability(site,active)",
    postgres: "CREATE TABLE _dever_auth_capability(key TEXT PRIMARY KEY,component TEXT NOT NULL,domain TEXT NOT NULL,site TEXT NOT NULL,action TEXT NOT NULL,active BOOLEAN NOT NULL); CREATE INDEX _dever_auth_capability_site ON _dever_auth_capability(site,active)",
};
pub const ROLES: [(&str, Sql); 4] = [
    ("_dever_role", ROLE),
    ("_dever_role_permission", GRANT),
    ("_dever_user_role", MEMBER),
    ("_dever_auth_capability", CAPABILITY),
];
