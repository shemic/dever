//! 排空真实队列，验证延迟、幂等、失败回滚和重试；不模拟 SQL 或确认结果。
use super::*;

#[test]
fn draining_jobs_keeps_the_network_driver_required_by_the_handler() {
    let root = directory("test-job-network");
    let domain = root.join("module/demo/work");
    let cases = root.join("test/demo/work");
    fs::create_dir_all(&domain).unwrap();
    fs::create_dir_all(&cases).unwrap();
    write_source(domain.join("data/main.dever"), "type Work { host:Text }").unwrap();
    fs::write(
        domain.join("api.dever"),
        "long job save(input:app.Input) retry(1) timeout(1000) = app.save",
    )
    .unwrap();
    write_source(
        domain.join("app/main.dever"),
        r#"
type Input {host:Text}
flow submit(host:Text) (out:Id)
| step | kind | do |
| out | calc | enqueue(job.save,Input {host=host},host) |
flow save(input:Input) ()
| step | kind | do |
| listener | flow | dever.net.listen(input.host,0) |
| - | flow | dever.net.closeListener(listener) |
| - | flow | persist(input) |
transaction flow persist(input:Input) ()
| step | kind | do |
| - | data | data.create({host=input.host}) |
"#,
    )
    .unwrap();
    fs::write(
        cases.join("network.dever"),
        r#"
flow network() ()
| step | kind | do |
| - | flow | app.submit("127.0.0.1") |
| done | calc | dever.test.drainJobs(1) |
| - | calc | assertEq(done,1) |
| saved | data | data.count() |
| - | calc | assertEq(saved,1) |
"#,
    )
    .unwrap();
    success(cli(&["fmt", root.to_str().unwrap()]));
    let output = success(cli(&["test", root.to_str().unwrap()]));
    assert!(output.contains("PASS demo.work.network"), "{output}");
}

#[test]
fn test_clock_drives_real_jobs_without_background_workers() {
    let root = directory("test-job-drain");
    let domain = root.join("module/demo/work");
    let cases = root.join("test/demo/work");
    fs::create_dir_all(&domain).unwrap();
    fs::create_dir_all(&cases).unwrap();
    write_source(
        domain.join("data/main.dever"),
        "type Work { label: Text unique }",
    )
    .unwrap();
    fs::write(
        domain.join("api.dever"),
        "job save(input:app.Input) retry(2) timeout(1000) = app.save",
    )
    .unwrap();
    write_source(
        domain.join("app/main.dever"),
        r#"
type Input { label:Text, accept:Bool }
flow submit(input:Input,key:Text) (out:Id)
| step | kind | do |
| out | calc | enqueue(job.save,input,key) |
flow delayed(input:Input,key:Text,at:DateTime) (out:Id)
| step | kind | do |
| out | calc | enqueueAt(job.save,input,key,at) |
flow save(input:Input) ()
| step | kind | do |
| - | data | data.create({label=input.label}) |
| - | check | input.accept else Invalid |
"#,
    )
    .unwrap();
    fs::write(cases.join("queue.dever"), r#"
flow queue() ()
| step | kind | do |
| first | flow | app.submit(app.Input {label="now",accept=true},"same") |
| duplicate | flow | app.submit(app.Input {label="now",accept=true},"same") |
| - | calc | assertEq(first,duplicate) |
| done | calc | dever.test.drainJobs(10) |
| - | calc | assertEq(done,1) |
| now | flow | dever.time.now() |
| before | flow | dever.time.unixMillis() |
| monotonic | flow | dever.time.monotonicNanos() |
| - | flow | app.delayed(app.Input {label="later",accept=true},"later",dever.time.add(now,dever.time.duration(100))) |
| early | calc | dever.test.drainJobs(10) |
| - | calc | assertEq(early,0) |
| - | calc | dever.test.advanceClock(100) |
| after | flow | dever.time.unixMillis() |
| elapsed | flow | dever.time.monotonicNanos() |
| - | calc | assertEq(after-before,100) |
| - | calc | assert(elapsed>=monotonic) |
| later | calc | dever.test.drainJobs(10) |
| - | calc | assertEq(later,1) |
| - | flow | app.submit(app.Input {label="rollback",accept=false},"retry") |
| failed | calc | dever.test.drainJobs(10) |
| - | calc | assertEq(failed,1) |
| - | calc | dever.test.advanceClock(1000) |
| retried | calc | dever.test.drainJobs(10) |
| - | calc | assertEq(retried,1) |
| empty | calc | dever.test.drainJobs(10) |
| - | calc | assertEq(empty,0) |
| count | data | data.count() |
| - | calc | assertEq(count,2) |
"#).unwrap();
    success(cli(&["fmt", root.to_str().unwrap()]));
    let output = success(cli(&["test", root.to_str().unwrap()]));
    assert!(output.contains("PASS demo.work.queue"), "{output}");
    assert!(!root.join("data").exists());
}

#[test]
fn test_schedule_uses_clock_and_drains_a_bounded_number_of_attempts() {
    let root = directory("test-schedule-drain");
    let domain = root.join("module/demo/work");
    let cases = root.join("test/demo/work");
    fs::create_dir_all(&domain).unwrap();
    fs::create_dir_all(&cases).unwrap();
    write_source(domain.join("data/main.dever"), "type Work { label:Text }").unwrap();
    write_source(
        domain.join("app/main.dever"),
        "flow save() ()\n| step | kind | do |\n| - | data | data.create({label=\"scheduled\"}) |",
    )
    .unwrap();
    fs::write(
        domain.join("api.dever"),
        "job save() retry(1) timeout(1000) = app.save\nschedule save = \"* * * * *\" = app.save",
    )
    .unwrap();
    fs::write(
        cases.join("schedule.dever"),
        r#"
flow schedule() ()
| step | kind | do |
| first | calc | dever.test.drainJobs(1) |
| - | calc | assertEq(first,1) |
| repeated | calc | dever.test.drainJobs(1) |
| - | calc | assertEq(repeated,0) |
| - | calc | dever.test.advanceClock(180000) |
| bounded | calc | dever.test.drainJobs(2) |
| - | calc | assertEq(bounded,2) |
| remaining | calc | dever.test.drainJobs(10) |
| - | calc | assertEq(remaining,1) |
| count | data | data.count() |
| - | calc | assertEq(count,4) |
"#,
    )
    .unwrap();
    success(cli(&["fmt", root.to_str().unwrap()]));
    assert!(success(cli(&["test", root.to_str().unwrap()])).contains("PASS demo.work.schedule"));
}

#[test]
fn importer_example_runs_real_jobs_and_rolls_back_partial_batches() {
    let root = directory("workflow-importer-jobs");
    let example = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../examples/next/workflows/module/demo/importer");
    let domain = root.join("module/demo/importer");
    let cases = root.join("test/demo/importer");
    fs::create_dir_all(domain.join("data")).unwrap();
    fs::create_dir_all(&cases).unwrap();
    // 使用样例原文件；独立验证导入队列，不引入支付/通知领域的外部合同。
    for name in [
        "flow/importer.dv",
        "loop/importer.dv",
        "api/importer.dv",
        "data/item.dv",
    ] {
        write_source(domain.join(name), fs::read(example.join(name)).unwrap()).unwrap();
    }
    fs::write(cases.join("behavior.dever"), r#"
flow behavior() ()
| step | kind | do |
| input | calc | app.Request {key="batch",rows=[app.Row {code="one",title=" First "},app.Row {code="two",title="Second"}]} |
| queued | flow | app.submit(input) |
| repeated | flow | app.submit(input) |
| - | calc | assertEq(queued,repeated) |
| done | calc | dever.test.drainJobs(1) |
| - | calc | assertEq(done,1) |
| count | data | data.item.count() |
| - | calc | assertEq(count,2) |
| first | data | data.item.first(code=="one") |
| - | check | first!=null else Invalid |
| - | calc | assertEq(first.title,"First") |
| - | flow | app.submit(app.Request {key="empty",rows=[]}) |
| empty | calc | dever.test.drainJobs(1) |
| - | calc | assertEq(empty,1) |
| after_empty | data | data.item.count() |
| - | calc | assertEq(after_empty,2) |
| - | flow | app.submit(app.Request {key="conflict",rows=[app.Row {code="three",title="Must roll back"},app.Row {code="one",title="Duplicate"}]}) |
| failed | calc | dever.test.drainJobs(1) |
| - | calc | assertEq(failed,1) |
| after_failure | data | data.item.count() |
| - | calc | assertEq(after_failure,2) |
| partial | data | data.item.exists(code=="three") |
| - | calc | assertEq(partial,false) |
| - | flow | app.submit(app.Request {key="after-failure",rows=[app.Row {code="four",title="Connection reused"}]}) |
| resumed | calc | dever.test.drainJobs(1) |
| - | calc | assertEq(resumed,1) |
| after_resume | data | data.item.count() |
| - | calc | assertEq(after_resume,3) |
"#).unwrap();
    success(cli(&["fmt", root.to_str().unwrap()]));
    let output = success(cli(&["test", root.to_str().unwrap()]));
    assert!(output.contains("PASS demo.importer.behavior"), "{output}");
}
