//! 指纹只包含稳定结构，不记录 OID 或序列当前值；按当前 schema 查表，避免同名误认。

use super::schema::migration;
use crate::database::Error;
use std::collections::BTreeMap;
use tokio_postgres::Transaction;

pub(in crate::database) async fn relation(
    transaction: &Transaction<'_>,
    table: &str,
) -> Result<Option<u32>, Error> {
    let row = transaction.query_opt("SELECT oid, relkind::text FROM pg_class WHERE relnamespace = current_schema()::regnamespace AND relname = $1", &[&table]).await?;
    row.map(|row| {
        if row.get::<_, String>(1) != "r" {
            return Err(migration("Model name refers to a non-table relation"));
        }
        Ok(row.get(0))
    })
    .transpose()
}

pub(super) async fn columns(
    transaction: &Transaction<'_>,
    relation: u32,
) -> Result<BTreeMap<String, String>, Error> {
    Ok(transaction.query("SELECT attname::text, format_type(atttypid,atttypmod) FROM pg_attribute WHERE attrelid=$1 AND attnum>0 AND NOT attisdropped ORDER BY attnum", &[&relation]).await?
        .iter().map(|row| (row.get(0), row.get(1))).collect())
}

pub(in crate::database) async fn fingerprint(
    transaction: &Transaction<'_>,
    relation: u32,
) -> Result<String, Error> {
    let mut groups = Vec::<Vec<String>>::new();
    for sql in [
        "SELECT json_build_array(a.attname,format_type(a.atttypid,a.atttypmod),a.attnotnull,a.attidentity,a.attgenerated,pg_get_expr(d.adbin,d.adrelid),a.attcollation::regcollation::text)::text FROM pg_attribute a LEFT JOIN pg_attrdef d ON d.adrelid=a.attrelid AND d.adnum=a.attnum WHERE a.attrelid=$1 AND a.attnum>0 AND NOT a.attisdropped ORDER BY a.attnum",
        "SELECT json_build_array(conname,contype,pg_get_constraintdef(oid),convalidated,condeferrable,condeferred)::text FROM pg_constraint WHERE conrelid=$1 ORDER BY conname",
        "SELECT json_build_array(c.relname,pg_get_indexdef(i.indexrelid),i.indisvalid,i.indisready,i.indislive)::text FROM pg_index i JOIN pg_class c ON c.oid=i.indexrelid WHERE i.indrelid=$1 ORDER BY c.relname",
        "SELECT json_build_array(a.attname,s.seqtypid::regtype::text,s.seqstart,s.seqincrement,s.seqmax,s.seqmin,s.seqcache,s.seqcycle)::text FROM pg_depend d JOIN pg_sequence s ON s.seqrelid=d.objid JOIN pg_attribute a ON a.attrelid=d.refobjid AND a.attnum=d.refobjsubid WHERE d.refclassid='pg_class'::regclass AND d.classid='pg_class'::regclass AND d.refobjid=$1 AND d.deptype IN ('a','i') ORDER BY a.attname",
        "SELECT json_build_array(tgenabled,pg_get_triggerdef(oid),md5(pg_get_functiondef(tgfoid)))::text FROM pg_trigger WHERE tgrelid=$1 AND NOT tgisinternal ORDER BY tgname",
    ] {
        groups.push(
            transaction
                .query(sql, &[&relation])
                .await?
                .iter()
                .map(|row| row.get(0))
                .collect(),
        );
    }
    serde_json::to_string(&groups).map_err(|_| migration("cannot encode database catalog"))
}

pub(super) async fn drop_indexes(
    transaction: &Transaction<'_>,
    relation: u32,
) -> Result<(), Error> {
    let rows = transaction.query("SELECT n.nspname::text,c.relname::text FROM pg_index i JOIN pg_class c ON c.oid=i.indexrelid JOIN pg_namespace n ON n.oid=c.relnamespace WHERE i.indrelid=$1 AND NOT EXISTS(SELECT 1 FROM pg_constraint WHERE conindid=i.indexrelid) ORDER BY c.relname", &[&relation]).await?;
    for row in rows {
        transaction
            .batch_execute(&format!(
                "DROP INDEX {}.{}",
                super::schema::quote(row.get(0)),
                super::schema::quote(row.get(1))
            ))
            .await?;
    }
    Ok(())
}
