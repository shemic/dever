//! 同一原生缓存预算分别核对起始与增长后的工作集，不更改业务负载或验收门槛。
use super::*;

#[test]
#[ignore = "two-minute SQLite page-cache diagnostic with 1048576 initial Model rows"]
fn bounded_small_cache_contention() {
    small_cache("api-tenant-cache-small", 32768);
}

#[test]
#[ignore = "two-minute SQLite page-cache diagnostic with 3200000 initial Model rows"]
fn bounded_small_cache_growth() {
    small_cache("api-tenant-cache-small-grown", 100000);
}

fn small_cache(label: &str, rows: i64) {
    let config = Config {
        rows,
        http_connections: 8,
        ..Config::contention()
    };
    super::exercise(
        label,
        serde_json::json!({"type":"sqlite","path":"data/control.db","tenant_directory":"data/tenants","max_connections":2,"cache_size_kib":64}),
        Run::Load(config),
    );
}
