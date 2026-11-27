//! 固定窗口统计和大型负载门槛；失败前也保存原始样本，不混入预热或预期拒绝。
use super::*;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
mod process;
pub(super) use process::ProcessSamples;

pub(super) fn pin_cpus(server: &Server, replica: Option<&Server>) {
    assert_eq!(
        fs::read_to_string("/sys/fs/cgroup/cpu.max").unwrap().trim(),
        "400000 100000"
    );
    assert_eq!(
        fs::read_to_string("/sys/fs/cgroup/memory.max")
            .unwrap()
            .trim(),
        "8589934592"
    );
    let list =
        std::env::var("DEVER_TEST_LOAD_CPUS").expect("set DEVER_TEST_LOAD_CPUS to four CPU IDs");
    let cpus: [u32; 4] = list
        .split(',')
        .map(str::parse::<u32>)
        .collect::<Result<Vec<_>, _>>()
        .expect("parse DEVER_TEST_LOAD_CPUS")
        .try_into()
        .expect("DEVER_TEST_LOAD_CPUS requires four CPU IDs");
    let mut distinct = cpus;
    distinct.sort_unstable();
    assert!(distinct.windows(2).all(|pair| pair[0] != pair[1]));
    let [first, second, third, driver] = cpus;
    let service = if replica.is_some() {
        list
    } else {
        format!("{first},{second},{third}")
    };
    let driver = driver.to_string();
    let processes = [Some(server), replica]
        .into_iter()
        .flatten()
        .map(|server| (server.child.id(), &service))
        .chain([(std::process::id(), &driver)]);
    for (pid, affinity) in processes {
        success(
            Command::new("taskset")
                .args(["-apc", affinity, &pid.to_string()])
                .output()
                .unwrap(),
        );
    }
    println!("Load CPU affinity: server={service}, driver={driver}");
}

pub(super) fn finish(
    config: Config,
    root: &Path,
    binary: &Path,
    elapsed: Duration,
    processes: ProcessSamples,
    samples: &[Samples],
) -> serde_json::Value {
    let ProcessSamples {
        combined: resources,
        replicas,
        postgres,
        ..
    } = processes;
    let warmup_ms = config.warmup_seconds * 1000;
    let measured = |time: u64| {
        time >= warmup_ms && (config.seconds == 0 || time < warmup_ms + config.seconds * 1000)
    };
    let mut windows: BTreeMap<u64, (Vec<u64>, usize)> = BTreeMap::new();
    let mut successful = Vec::new();
    let mut rejected = 0;
    for (time, latency, status) in samples.iter().flat_map(|sample| &sample.latency) {
        if !measured(*time) {
            continue;
        }
        let (window, conflicts) = windows.entry((time - warmup_ms) / 60000).or_default();
        if *status == 200 {
            successful.push(*latency);
            window.push(*latency);
        } else {
            assert_eq!(*status, 409);
            rejected += 1;
            *conflicts += 1;
        }
    }
    successful.sort_unstable();
    let quantile = |values: &[u64], p: usize| values[(values.len() * p).div_ceil(100) - 1];
    let duration = if config.seconds == 0 {
        elapsed.as_secs_f64()
    } else {
        config.seconds as f64
    };
    let windows: Vec<_> = windows
        .into_iter()
        .map(|(index, (mut times, conflicts))| {
            times.sort_unstable();
            let seconds = (duration - index as f64 * 60.0).min(60.0);
            serde_json::json!({"index":index,"seconds":seconds,"successes":times.len(),
            "expected_conflicts":conflicts,"success_throughput":times.len() as f64/seconds,
            "p50_ns":quantile(&times,50),"p95_ns":quantile(&times,95),"p99_ns":quantile(&times,99)})
        })
        .collect();
    let measured_resources: Vec<_> = resources
        .iter()
        .filter(|sample| measured(sample["elapsed_ms"].as_u64().unwrap()))
        .collect();
    let peak = |field: &str| {
        measured_resources
            .iter()
            .map(|sample| sample[field].as_u64().unwrap())
            .max()
            .unwrap()
    };
    let midpoint = warmup_ms + (duration * 500.0) as u64;
    let (first, second): (Vec<_>, Vec<_>) = measured_resources
        .iter()
        .partition(|sample| sample["elapsed_ms"].as_u64().unwrap() < midpoint);
    let rss_median = |samples: Vec<&&serde_json::Value>| {
        median(
            samples
                .iter()
                .map(|sample| sample["rss_kib"].as_u64().unwrap())
                .collect(),
        )
    };
    let first_rss = rss_median(first);
    let second_rss = rss_median(second);
    let slope_ok = first_rss
        .zip(second_rss)
        .is_some_and(|(first, second)| second <= first * 1.10);
    let resource_ok =
        peak("rss_kib") <= 262144 && peak("descriptors") <= 512 && peak("threads") <= 32;
    let windows_ok = windows.iter().all(|window| {
        window["success_throughput"].as_f64().unwrap() >= 1000.0
            && window["p99_ns"].as_u64().unwrap() <= 200000000
    });
    let slo_ok = windows.len() == 60
        && measured_resources.len() >= 3600
        && resource_ok
        && slope_ok
        && windows_ok;
    let digest = |path: &Path| format!("{:x}", Sha256::digest(fs::read(path).unwrap()));
    let setting: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("config/setting.json")).unwrap()).unwrap();
    // 大量逐请求样本单独写一次，后续更新业务核对状态时只重写小型摘要。
    let raw = root.join("load-samples.json");
    let mut output = std::io::BufWriter::new(fs::File::create(&raw).unwrap());
    serde_json::to_writer(
        &mut output,
        &samples
            .iter()
            .map(|sample| &sample.latency)
            .collect::<Vec<_>>(),
    )
    .unwrap();
    output.into_inner().unwrap();
    let mut report = serde_json::json!({"config":config,"seconds":duration,"total_seconds":elapsed.as_secs_f64(),
        "allocation_profiler":std::env::var_os("DEVER_TEST_HEAPTRACK_PRELOAD").map(PathBuf::from),
        "service_configuration":{"backend":setting["database"]["default"]["type"],"http_limits":setting["http"]["limits"],"tenant":setting["tenant"],
            "job":setting["job"],"connections_per_pool":setting["database"]["default"]["max_connections"],
            "sqlite_cache_size_kib_per_connection":setting["database"]["default"]["cache_size_kib"]},
        "contract":"Real release Dever HTTP/Model tenant project using the recorded backend, signed Cookie, live Provider/roles/component checks; deterministic ten-request cycle: seven full-record page reads, one transaction write, one durable user Job and one expected rollback conflict. Each request opens its own connection through the existing Server helper. Preparation, warmup, queue drain and final SQL verification are outside measured time.",
        "limitations":"Current Dever only; not a four-way performance result, complete PostgreSQL/Worker/cron matrix or universal large-project readiness. Bounded profiles verify functionality and capacity only; they do not evaluate one-hour SLOs.",
        "binary_sha256":digest(binary),"compiler_sha256":digest(Path::new(env!("CARGO_BIN_EXE_dever"))),
        "test_binary_sha256":digest(&std::env::current_exe().unwrap()),
        "fixture_sha256":format!("{:x}",Sha256::digest(include_str!("../../tenant.rs"))),
        "load_source_sha256":format!("{:x}",Sha256::digest(include_str!("../load.rs"))),
        "metrics_source_sha256":format!("{:x}",Sha256::digest(include_str!("metrics.rs"))),
        "requests":successful.len()+rejected,"successful_requests":successful.len(),
        "submitted_jobs_including_warmup":samples.iter().map(|sample| sample.jobs).sum::<i64>(),
        "success_throughput":successful.len() as f64/duration,"expected_conflicts":rejected,
        "p50_ns":quantile(&successful,50),"p95_ns":quantile(&successful,95),"p99_ns":quantile(&successful,99),
        "windows":windows,"resources":resources,"peak_rss_kib":peak("rss_kib"),
        "peak_descriptors":peak("descriptors"),"peak_threads":peak("threads"),
        "rss_trend":{"first_half_median_kib":first_rss,"second_half_median_kib":second_rss,
            "ratio":first_rss.zip(second_rss).map(|(first,second)|second/first)},
        "slo_evaluated":config.evaluate_slo,"performance_slo_passed":if config.evaluate_slo {Some(slo_ok)} else {None},
        "slo_passed":if config.evaluate_slo {Some(false)} else {None},
        "slo_targets":{"window_seconds":60,"windows":60,"min_success_qps":1000,"max_p99_ns":200000000,
            "max_rss_kib":262144,"max_descriptors":512,"max_threads":32,"max_rss_half_median_ratio":1.10},
        "raw_columns":["completion_ms","latency_ns","status"],"raw_samples_file":"load-samples.json",
        "functional_verified":false});
    report["service_instances"] = (1 + usize::from(config.replica)).into();
    if config.replica {
        report["replica_resource_samples"] = serde_json::json!(replicas);
        report["postgres_resource_samples"] = serde_json::json!(postgres);
    }
    save(root, &report);
    println!(
        "Tenant load measured: {} requests; {}",
        successful.len() + rejected,
        root.join("load-results.json").display()
    );
    report
}

fn median(mut values: Vec<u64>) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_unstable();
    let middle = values.len() / 2;
    Some(if values.len().is_multiple_of(2) {
        values[middle - 1] as f64 / 2.0 + values[middle] as f64 / 2.0
    } else {
        values[middle] as f64
    })
}

#[test]
fn rss_median_uses_every_sample_and_does_not_treat_missing_measurements_as_zero() {
    assert_eq!(median(vec![]), None);
    assert_eq!(median(vec![100, 130, 110]), Some(110.0));
    assert_eq!(median(vec![120, 100, 110, 130]), Some(115.0));
    assert_eq!(median(vec![100, 100, 200]), Some(100.0));
}

pub(super) fn save(root: &Path, report: &serde_json::Value) {
    fs::write(
        root.join("load-results.json"),
        serde_json::to_vec(report).unwrap(),
    )
    .unwrap();
}
