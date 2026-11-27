"""同场持久 Job 对照：入队、去重、事务回滚、过期恢复和真实 Worker 退出。"""
import argparse
import json
import os
from pathlib import Path
import shutil
import signal
import sqlite3
import statistics
import subprocess
import time

from scale import execute, fingerprint


def connect(path):
    return sqlite3.connect(f"file:{path}?mode=rw", uri=True, timeout=30)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--artifacts", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--functional-only", action="store_true",
                        help="verify freshly built peers without repeating timed samples")
    parser.add_argument("--resource-reference", type=Path,
                        help="add the per-operation independent resource peer; retain the original Rust peer")
    parser.add_argument("--resource-baseline", type=Path,
                        help="retain the earlier resource peer without per-Job descendant drain")
    parser.add_argument("--contract-reference", type=Path,
                        help="add independent System declaration/execution checks; retain all lighter peers")
    parser.add_argument("--current", type=Path,
                        help="measure a candidate alongside the unchanged original new-version binary")
    parser.add_argument("--intermediate", type=Path,
                        help="retain a previously measured candidate in the same run")
    args = parser.parse_args()
    root = args.artifacts.resolve(strict=True)
    output = args.output.absolute()
    output.mkdir(parents=True, exist_ok=False)
    binaries = {"new": root / "new-app", "old": root / "old-app",
                "rust": root / "rust/target/release/job-peer", "go": root / "go-app"}
    databases = {name: root / name / "queue.db" for name in ("new", "old")}
    tables = {"new": "benchmark_queue", "old": "benchmark_queue_model",
              "rust": "benchmark_queue", "go": "benchmark_queue"}
    if args.current:
        binaries["previous"] = binaries["new"]
        binaries["new"] = args.current.resolve(strict=True)
        databases["previous"] = databases["new"]
        tables["previous"] = tables["new"]
    if args.intermediate:
        binaries["intermediate"] = args.intermediate.resolve(strict=True)
        databases["intermediate"] = databases["new"]
        tables["intermediate"] = tables["new"]
    references = ["rust", "go"]
    if args.resource_reference:
        binaries["rust-resource"] = args.resource_reference.resolve(strict=True)
        tables["rust-resource"] = "benchmark_queue"
        references.append("rust-resource")
    if args.resource_baseline:
        binaries["rust-resource-baseline"] = args.resource_baseline.resolve(strict=True)
        tables["rust-resource-baseline"] = "benchmark_queue"
        references.append("rust-resource-baseline")
    if args.contract_reference:
        binaries["rust-contract"] = args.contract_reference.resolve(strict=True)
        tables["rust-contract"] = "benchmark_queue"
        references.append("rust-contract")
    with connect(databases["new"]) as connection:
        schema = [row[0] for row in connection.execute(
            "SELECT sql FROM sqlite_master WHERE sql IS NOT NULL AND (tbl_name='_dever_job' OR tbl_name='benchmark_queue') ORDER BY type DESC")]
    for name in references:
        databases[name] = output / (name + ".db")
        with sqlite3.connect(databases[name]) as connection:
            for sql in schema:
                connection.execute(sql)
    sources = [Path(__file__), Path(__file__).with_name("job_build.py")]
    core = Path(__file__).resolve().parents[2]
    sources += list(core.joinpath("rust/src").rglob("*.rs"))
    sources += list(core.joinpath("lib").rglob("*.dv"))
    sources += [core / "rust/Cargo.toml", core / "rust/src/runtime/Cargo.toml", core / "rust/Cargo.lock"]
    sources += list(Path(__file__).parent.joinpath("fixtures/job").iterdir())
    sources += [p for name in ("new", "old") for p in root.joinpath(name, "module").rglob("*.dever")]
    sources += [root / name for name in ("rust/main.rs", "rust/Cargo.toml", "rust/Cargo.lock", "go/main.go", "go/go.mod", "go/go.sum", "build.json")]
    # 冻结的早期轻量参考为单文件；新构建提取了共用 SQL，快照须包含实际模块。
    if (root / "rust/queue.rs").exists():
        sources.append(root / "rust/queue.rs")
    sources += [root / name / "config/setting.json" for name in ("new", "old")]
    for name in ("rust-resource", "rust-resource-baseline", "rust-contract"):
        if name in binaries:
            peer = binaries[name].parents[2]
            sources += [peer / filename for filename in ("main.rs", "queue.rs", "sqlite_resource.rs", "Cargo.toml", "Cargo.lock")]
            if name == "rust-contract":
                sources.append(peer / "contract.rs")
    report = dict(rounds=0 if args.functional_only else 7, warmups=0 if args.functional_only else 1, sizes=[1, 32, 256, 1024],
        contract="Single worker, WAL/NORMAL SQLite, two pooled connections, typed JSON payload, active key uniqueness, random 128-bit IDs and lease tokens, 10s lease, 1s handler deadline, two total attempts, 1ms retry/poll. Claim commits separately; business write and owner-checked completion share one transaction. Negative amount rolls back before retry. Stop sends SIGTERM and waits for actual process exit.",
        limitations="Bounded System Job workload; not full auth/tenant/cron/external Worker equivalence. Rust uses independent Tokio/deadpool/rusqlite, Go database/sql. References perform business write and ack in one worker-side operation; Dever has per-operation async handoffs, generic fault/schema checks and Scope cleanup. Tail SQL polling is included in wall time and recorded; it is not per-job latency. No claim of equal full resource cost from this workload.",
        binaries={name:dict(path=str(p), sha256=fingerprint(p), bytes=p.stat().st_size) for name,p in binaries.items()},
        sources={str(p):fingerprint(p) for p in sources},
        source_lines={str(p):len(p.read_text().splitlines()) for p in sources},
        schema=schema, functional=[], samples=[])
    if args.resource_reference:
        report["resource_contract"] = "Separate BEGIN, each enqueue, full business-record return, owner-checked acknowledgement and COMMIT cross bounded blocking handoffs. Per-operation deadlines, transaction discard on cancellation, eight worker permits and panic recording use the same independent resource module as the Model reference. Every Job drains blocking descendants before acknowledgement, retains handler/cleanup failures including async panic, and rechecks the handler deadline after drain. The single worker reuses its TaskTracker; no other Job can run concurrently on it. The original lighter Rust binary is retained unchanged. This still does not implement generic Dever schema/auth/tenant/cron or nested Task semantics."
    if args.resource_baseline:
        report["resource_baseline_contract"] = "Original per-operation independent reference, with handler timeout and process-exit drain but no per-Job descendant drain or post-drain deadline check. Retained unchanged; its earlier results are not replaced by the stronger reference."
    if args.contract_reference:
        report["system_contract_reference"] = "Independent per-operation resource peer plus full persisted target/schema/policy/physical queue checks, one typed Execution decode and bounded typed payload decode, rejected jobs blocked without business writes. Reads the same nine claim columns and uses the same pending/expired merge as Dever. Uses its own static declaration and has no user Provider, tenant catalog, cron or external Worker. Rejections may precede BEGIN; valid jobs keep the same operation handoffs and descendant drain. Lighter peers remain unchanged."
    snapshots = output / "sources"
    snapshots.mkdir()
    for index, path in enumerate(sources):
        shutil.copyfile(path, snapshots / f"{index}-{path.name}")
    for name, binary in binaries.items():
        shutil.copyfile(binary, output / (name + "-binary"))

    def save():
        (output / "results.json").write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")

    def command(name, operation, payload=None):
        if name == "old" and operation == "submitAll":
            operation = "submit_all"
        if name in ("new", "old", "previous", "intermediate"):
            project = "old" if name == "old" else "new"
            argv = [str(binaries[name]), "--config", str(root / project / "config/setting.json"),
                    "worker" if operation == "worker" else "benchmark.queue." + operation]
            if name == "old" and operation == "worker":
                argv.pop()
        else:
            argv = [str(binaries[name]), str(databases[name]), operation]
        if payload is not None:
            argv.append(json.dumps(payload, ensure_ascii=False))
        return argv

    def reset(name):
        # 只清空本基准新建的数据库；没有工作进程时执行。
        with connect(databases[name]) as connection:
            connection.execute("DELETE FROM _dever_job")
            connection.execute(f'DELETE FROM "{tables[name]}"')

    def submit(name, inputs, label):
        row = execute(command(name, "submitAll", {"inputs":inputs}), output, label, 120)
        assert row["exit_code"] == 0, row
        value = json.loads(Path(row["stdout"]).read_text())
        if name in ("new", "old", "previous", "intermediate"):
            assert value["code"] == 0, value
            value = value["data"]
        assert len(value) == len(inputs) and all(isinstance(item,str) and item for item in value), value
        row["checked"] = True
        return value, row

    def worker(name, completed, label, dead=0, blocked=0):
        outpath, errpath = output / (label+".stdout"), output / (label+".stderr")
        started = time.monotonic()
        polls = 0
        with outpath.open("xb") as out, errpath.open("xb") as err:
            process = subprocess.Popen(command(name, "worker"), stdout=out, stderr=err, start_new_session=True)
            try:
                with connect(databases[name]) as connection:
                    while True:
                        states = dict(connection.execute("SELECT state,count(*) FROM _dever_job GROUP BY state"))
                        polls += 1
                        if (states.get("completed",0), states.get("dead",0), states.get("blocked",0)) == (completed, dead, blocked):
                            drained = time.monotonic()
                            break
                        assert process.poll() is None, (name, process.returncode, errpath.read_text())
                        assert time.monotonic()-started < 120, (name, states, errpath.read_text())
                        time.sleep(.001)
                os.kill(process.pid, signal.SIGTERM)
                deadline = time.monotonic()+10
                while True:
                    pid, status, usage = os.wait4(process.pid, os.WNOHANG)
                    if pid:
                        process.returncode = os.waitstatus_to_exitcode(status)
                        break
                    assert time.monotonic() < deadline, "worker did not release its process"
                    time.sleep(.001)
                assert process.returncode == 0, (name, process.returncode, errpath.read_text())
            finally:
                if process.returncode is None:
                    process.kill()
                    process.wait()
        return dict(seconds=time.monotonic()-started, drain_seconds=drained-started,
            shutdown_seconds=time.monotonic()-drained, polls=polls, exit_code=process.returncode,
            user_cpu_seconds=usage.ru_utime, system_cpu_seconds=usage.ru_stime,
            peak_rss_kib=usage.ru_maxrss, stdout=str(outpath), stderr=str(errpath), checked=True)

    def verify(name, expected):
        with connect(databases[name]) as connection:
            actual = connection.execute(f'SELECT name,amount FROM "{tables[name]}" ORDER BY name').fetchall()
            assert actual == sorted(expected), (name, actual[:10], expected[:10])
            metadata = connection.execute(f'SELECT id,created_at FROM "{tables[name]}"').fetchall()
            assert all(identifier > 0 and 0 < created <= int(time.time()*1000) for identifier,created in metadata)
            assert connection.execute("SELECT count(*) FROM _dever_job WHERE state IN ('completed','dead') AND (token IS NOT NULL OR lease_until IS NOT NULL)").fetchone() == (0,)
            assert connection.execute("PRAGMA quick_check").fetchone() == ("ok",)

    save()
    for name in binaries:
        reset(name)
        payloads = [{"name":"中文 ' OR 1=1 --", "amount":7}, {"name":"reject", "amount":-10},
                    {"name":"expired", "amount":2}, {"name":"future", "amount":3}]
        ids, row = submit(name, payloads, name+"-submit")
        duplicate, duplicate_row = submit(name, payloads, name+"-duplicate")
        assert duplicate == ids
        with connect(databases[name]) as connection:
            connection.execute("UPDATE _dever_job SET state='running',attempt=1,token='expired-owner',lease_until=0 WHERE task_key='expired'")
            connection.execute("UPDATE _dever_job SET available_at=? WHERE task_key='future'", (4102444800000,))
        worked = worker(name, 2, name+"-functional-worker", dead=1)
        verify(name, [(payloads[0]["name"],28), ("expired",13)])
        with connect(databases[name]) as connection:
            states = {key:(state,attempt) for key,state,attempt in connection.execute("SELECT task_key,state,attempt FROM _dever_job")}
            assert states["reject"] == ("dead",2) and states["expired"] == ("completed",2) and states["future"] == ("pending",0), states
        repeated, repeated_row = submit(name, payloads[:1], name+"-reuse-key")
        assert repeated[0] != ids[0]
        worker(name, 3, name+"-reuse-worker", dead=1)
        verify(name, [(payloads[0]["name"],28)]*2+[("expired",13)])
        report["functional"].append(dict(implementation=name, checked=True, enqueue=row, duplicate=duplicate_row,
            worker=worked, reuse=repeated_row, states=states)); save()
        if name == "rust-contract":
            columns = ["target", "schema", "payload", "execution", "execution_tenant", "retries", "timeout_ms"]
            records = []
            for implementation in ("new", name):
                with connect(databases[implementation]) as connection:
                    records.append(connection.execute(
                        f'SELECT {",".join(columns)} FROM _dever_job WHERE task_key=? LIMIT 1', (payloads[0]["name"],)).fetchone())
            assert records[0] == records[1], ("persisted System contract differs", records)
            report["system_contract_persisted_record"] = dict(zip(columns, records[0])); save()

    if args.contract_reference:
        changes = [
            ("target", "missing.handler"), ("schema", "obsolete"),
            ("retries", 3), ("timeout_ms", 1001), ("execution_tenant", 1),
            ("execution", '{"kind":"System","tenant":1}'),
            ("execution", '{"kind":"System","tenant":null,"unknown":true}'),
            ("execution", '{"kind":"System","kind":"System"}'),
            ("execution", '{"kind":"System","tenant":"wrong"}'),
            ("execution", '{"kind":"User","provider":"absent","subject":"user","session":"session","site":"front","tenant":null,"tenant_id":null,"permission":"benchmark.queue.publish"}'),
            ("payload", '{"name":"wrong","amount":"wrong"}'),
            ("payload", '{"name":"duplicate","amount":1,"amount":2}'),
            ("payload", '{"name":"unknown","amount":1,"unknown":true}'),
            ("payload", '["positional",1]'),
            ("payload", 'null'),
            ("payload", '{"name":"missing"}'),
            ("payload", '{"name":"trailing","amount":1} true'),
        ]
        for name in ("new", "rust-contract"):
            reset(name)
            payloads = [{"name":f"contract-{index}", "amount":2} for index in range(len(changes)+1)]
            submit(name, payloads, name+"-contract-submit")
            with connect(databases[name]) as connection:
                for index, (column, value) in enumerate(changes):
                    connection.execute(f'UPDATE _dever_job SET "{column}"=? WHERE task_key=?', (value, payloads[index]["name"]))
            worked = worker(name, 1, name+"-contract-worker", blocked=len(changes))
            verify(name, [(payloads[-1]["name"], 13)])
            with connect(databases[name]) as connection:
                states = connection.execute("SELECT task_key,state,attempt FROM _dever_job ORDER BY task_key").fetchall()
                assert all(attempt == 1 for _, _, attempt in states), states
                assert connection.execute("SELECT count(*) FROM _dever_job WHERE token IS NOT NULL OR lease_until IS NOT NULL").fetchone() == (0,)
            report["functional"].append(dict(implementation=name, contract_checked=True,
                rejected=len(changes), valid_control=1, states=states, worker=worked)); save()

    if args.functional_only:
        print(json.dumps({"functional": len(report["functional"]), "timed_samples": 0}))
        return

    os.sched_setaffinity(0, {0})
    os.environ["GOMAXPROCS"] = "1"
    names = list(binaries)
    for repeat in range(-1,7):
        assert all(fingerprint(Path(path)) == sha for path,sha in report["sources"].items())
        assert all(fingerprint(p) == report["binaries"][name]["sha256"] for name,p in binaries.items())
        for size in report["sizes"]:
            payloads = [{"name":f"job-{i:06}","amount":i} for i in range(size)]
            for offset in range(len(names)):
                name = names[(repeat+1+offset)%len(names)]
                reset(name)
                label = f"{repeat+1}-{size}-{name}"
                ids, row = submit(name, payloads, label+"-enqueue")
                assert len(set(ids)) == size
                queued, duplicate = submit(name, payloads, label+"-duplicate")
                assert queued == ids
                finished = worker(name, size, label+"-worker")
                verify(name, [(p["name"],p["amount"]*3+7) for p in payloads])
                report["samples"].append(dict(implementation=name,size=size,warmup=repeat<0,
                    enqueue=row, duplicate=duplicate, worker=finished, checked=True)); save()
    report["medians"] = []
    for size in report["sizes"]:
        for name in names:
            rows = [r for r in report["samples"] if not r["warmup"] and r["size"]==size and r["implementation"]==name]
            for phase in ("enqueue","duplicate","worker"):
                report["medians"].append(dict(size=size,implementation=name,phase=phase,
                    seconds=statistics.median(r[phase]["seconds"] for r in rows),
                    cpu_seconds=statistics.median(r[phase]["user_cpu_seconds"]+r[phase]["system_cpu_seconds"] for r in rows)))
    save()
    print(json.dumps(report["medians"], indent=2))


if __name__ == "__main__":
    main()
