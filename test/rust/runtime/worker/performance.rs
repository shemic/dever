//! 固定轮次的真实 Worker 回包对照；启动和输入准备在计时外，原始样本全部输出。
use super::*;
use std::{path::PathBuf, time::Instant};

static BENCH: Contract = Contract {
    port: "demo.bench",
    schema: "worker-reply-bench",
    adapter: "default",
    capabilities: &[],
    operations: &["echo"],
};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Echo {
    out: String,
}

async fn echo(
    scope: &task::Scope,
    executable: &Arc<dever_runtime::process::Executable>,
    input: Json,
) -> String {
    let response = worker::call(
        scope,
        executable,
        &BENCH,
        || Ok(Json::null()),
        "echo",
        input,
    )
    .await
    .unwrap();
    let decoded = match &response.reply {
        Reply::Result(payload) => {
            serde_json::from_slice::<Echo>(payload.as_ref()).map_err(|e| e.to_string())
        }
        _ => Err("expected echo result".into()),
    };
    response.finish(decoded).await.unwrap().out
}

#[test]
#[ignore = "explicit release performance probe; requires precompiled worker fixture"]
fn worker_reply_cost() {
    let fixture = PathBuf::from(
        std::env::var_os("DEVER_WORKER_BENCH_FIXTURE")
            .expect("precompiled Worker fixture is required"),
    );
    let executable = Arc::new(fixture.as_path().into());
    task::run(true, 32, async |scope| {
        println!("case,sample,iterations,elapsed_ns,checksum");
        for (size, iterations) in [(64, 512), (65_536, 64), (1_048_576, 8)] {
            let text = "雪🙂".repeat(size / 7);
            let input = Json::encode(&serde_json::json!({"value": text})).unwrap();
            assert_eq!(echo(scope, &executable, input.clone()).await, text);
            // 一次预热和七次测量；响应内容核对在计时后进行，保留所有响应到本轮结束。
            for sample in -1..7 {
                let inputs = vec![input.clone(); iterations];
                let mut results = Vec::with_capacity(iterations);
                let started = Instant::now();
                for input in inputs {
                    results.push(echo(scope, &executable, input).await);
                }
                let elapsed = started.elapsed().as_nanos();
                assert!(results.iter().all(|value| *value == text));
                println!(
                    "worker_reply_{size},{sample},{iterations},{elapsed},{}",
                    text.len() * iterations
                );
            }
        }
        Ok::<_, String>(())
    })
    .unwrap()
    .unwrap();
}
