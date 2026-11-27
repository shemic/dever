//! 两个服务进程的份额单列；PostgreSQL 用 PSS 避免将共享页重复计入。
use super::*;
use serde_json::{Value, json};

pub(in crate::api::tenant::load) struct ProcessSamples {
    database: Option<u32>,
    pub(super) combined: Vec<Value>,
    pub(super) replicas: Vec<[Value; 2]>,
    pub(super) postgres: Vec<Value>,
}

impl ProcessSamples {
    pub(in crate::api::tenant::load) fn new(replica: bool) -> Self {
        Self {
            database: replica.then(|| {
                std::env::var("DEVER_TEST_POSTGRES_PID")
                    .unwrap()
                    .parse()
                    .unwrap()
            }),
            combined: Vec::new(),
            replicas: Vec::new(),
            postgres: Vec::new(),
        }
    }

    pub(in crate::api::tenant::load) fn sample(
        &mut self,
        server: &Server,
        replica: Option<&Server>,
        begin: Instant,
    ) -> &Value {
        let mut combined = resources(server.child.id(), begin);
        if let Some(replica) = replica {
            let first = combined.clone();
            let second = resources(replica.child.id(), begin);
            for field in [
                "rss_kib",
                "anonymous_rss_kib",
                "file_rss_kib",
                "data_kib",
                "threads",
                "descriptors",
                "cpu_ticks",
            ] {
                combined[field] =
                    (first[field].as_u64().unwrap() + second[field].as_u64().unwrap()).into();
            }
            self.replicas.push([first, second]);
        }
        if let Some(pid) = self.database
            && self.combined.len().is_multiple_of(20)
        {
            self.postgres.push(database_resources(pid, begin));
        }
        self.combined.push(combined);
        self.combined.last().unwrap()
    }
}

fn database_resources(pid: u32, begin: Instant) -> Value {
    let parent = pid.to_string();
    let children = fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).unwrap();
    let mut pss = 0;
    let mut rss = 0;
    let mut ticks = 0;
    let mut processes = 0;
    for (index, pid) in std::iter::once(parent.as_str())
        .chain(children.split_whitespace())
        .enumerate()
    {
        let read = |file| match fs::read_to_string(format!("/proc/{pid}/{file}")) {
            // 已退出的后端由 postmaster 的子进程 CPU 计数回收；没有可采样的 RSS。
            Err(error) if index != 0 && matches!(error.raw_os_error(), Some(2 | 3)) => None,
            result => Some(result.unwrap()),
        };
        let Some(stat) = read("stat") else { continue };
        ticks += cpu_ticks(&stat, index == 0);
        let Some(memory) = read("smaps_rollup") else {
            continue;
        };
        let kib = |field| {
            memory
                .lines()
                .find_map(|line| line.strip_prefix(field))
                .unwrap()
                .split_whitespace()
                .next()
                .unwrap()
                .parse::<u64>()
                .unwrap()
        };
        pss += kib("Pss:");
        rss += kib("Rss:");
        processes += 1;
    }
    json!({"elapsed_ms":begin.elapsed().as_millis(),"cpu_ticks":ticks,"pss_kib":pss,
        "rss_sum_kib":rss,"processes":processes})
}

fn cpu_ticks(stat: &str, include_reaped_children: bool) -> u64 {
    stat.rsplit_once(')')
        .unwrap()
        .1
        .split_whitespace()
        .skip(11)
        .take(if include_reaped_children { 4 } else { 2 })
        .map(|field| field.parse::<u64>().unwrap())
        .sum()
}

fn resources(pid: u32, begin: Instant) -> serde_json::Value {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
    let field = |name| {
        status
            .lines()
            .find(|line| line.starts_with(name))
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse::<u64>()
            .unwrap()
    };
    let descriptors = fs::read_dir(format!("/proc/{pid}/fd")).unwrap().count();
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap();
    serde_json::json!({"elapsed_ms":begin.elapsed().as_millis(),"rss_kib":field("VmRSS:"),
        "anonymous_rss_kib":field("RssAnon:"),"file_rss_kib":field("RssFile:"),
        "data_kib":field("VmData:"),"threads":field("Threads:"),"descriptors":descriptors,
        "cpu_ticks":cpu_ticks(&stat, false)})
}
