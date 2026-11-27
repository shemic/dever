CREATE TABLE IF NOT EXISTS _dever_history (name TEXT PRIMARY KEY, definition TEXT NOT NULL, catalog TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS _dever_migration (model TEXT NOT NULL, position BIGINT NOT NULL, name TEXT NOT NULL, revision TEXT NOT NULL, PRIMARY KEY(model,position), UNIQUE(model,name));
CREATE TABLE IF NOT EXISTS _dever_changes (topic TEXT PRIMARY KEY, revision TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS _dever_seed (model TEXT PRIMARY KEY, revision TEXT NOT NULL);

CREATE TABLE IF NOT EXISTS _dever_model_count (
    model TEXT NOT NULL,
    shard INTEGER NOT NULL,
    total BIGINT NOT NULL,
    PRIMARY KEY (model, shard)
) WITH (fillfactor=75);

-- 批量写入只更新一个分片，计数随 Model 写入一起提交或回滚。
CREATE OR REPLACE FUNCTION _dever_adjust_model_count() RETURNS trigger
LANGUAGE plpgsql SET search_path FROM CURRENT AS $function$
DECLARE delta BIGINT;
BEGIN
    CASE TG_OP
    WHEN 'TRUNCATE' THEN
        DELETE FROM _dever_model_count WHERE model = TG_TABLE_NAME;
        RETURN NULL;
    WHEN 'INSERT' THEN SELECT COUNT(*) INTO delta FROM dever_inserted;
    WHEN 'DELETE' THEN SELECT -COUNT(*) INTO delta FROM dever_deleted;
    END CASE;

    -- 同一连接在事务内只锁一个分片，其他连接可并行写入。
    IF delta <> 0 THEN
        INSERT INTO _dever_model_count VALUES (TG_TABLE_NAME, pg_backend_pid() % 64, delta)
        ON CONFLICT (model, shard) DO UPDATE SET total = _dever_model_count.total + excluded.total;
    END IF;
    RETURN NULL;
END
$function$;
