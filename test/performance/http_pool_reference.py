"""顺序 HTTP/1 连接复用；独立 Rust 直接使用相同 Hyper 连接池。"""
from http_reference import source as single_source


def source(language):
    if language == "dever":
        return '''setting port: Int
flow exchange(value: Int, client: dever.system.HttpClient) (out: Int)
| step | kind | do |
| body | calc | dever.bytes.fromText(int.toText(value)) |
| request | calc | dever.http.Request { method = "POST", target = "/echo", headers = [], body = body } |
| response | flow | dever.http.request(client, request) |
| - | check | response.status == 200 else Invalid |
| - | check | response.body == body else Invalid |
| out | calc | 1 |
loop measure(n: Int, client: dever.system.HttpClient) (out: Int)
| each value in range(0, n) | result |
| out | sum exchange(value, client) |
flow start(n: Int) (out: Int)
| step | kind | do |
| origin | calc | "http://127.0.0.1:" + int.toText(port) |
| client | flow | dever.http.client(origin, dever.tls.system(), dever.http.defaultLimits(), dever.http.defaultPoolLimits()) |
| out | loop | measure(n, client) |
| - | flow | dever.http.closeClient(client) |
cmd bench = start
'''
    if language == "go":
        return single_source("go").replace("DisableKeepAlives: true", "MaxIdleConnsPerHost: 32, MaxConnsPerHost: 32").replace('        request.Host = "localhost"\n', '')
    if language != "rust":
        raise ValueError(language)
    return '''use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper_util::{client::legacy::{Client, connect::HttpConnector}, rt::{TokioExecutor, TokioTimer}};
use serde::Deserialize;
use std::time::Duration;
#[derive(Deserialize)] #[serde(deny_unknown_fields)] struct Root { module: Module }
#[derive(Deserialize)] #[serde(deny_unknown_fields)] struct Module { main: Domain }
#[derive(Deserialize)] #[serde(deny_unknown_fields)] struct Domain { main: Settings }
#[derive(Deserialize)] #[serde(deny_unknown_fields)] struct Settings { port: u16 }
fn main() {
    let n: i64 = std::env::args().nth(1).unwrap().parse().unwrap();
    let data = std::fs::read(std::env::args().nth(2).unwrap()).unwrap();
    let config: Root = serde_json::from_slice(&data).unwrap();
    let uri: hyper::Uri = format!("http://127.0.0.1:{}/echo", config.module.main.main.port).parse().unwrap();
    let total = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
        let mut connector = HttpConnector::new();
        connector.set_nodelay(true);
        connector.set_connect_timeout(Some(Duration::from_secs(5)));
        let client: Client<_, Full<Bytes>> = Client::builder(TokioExecutor::new())
            .pool_timer(TokioTimer::new()).timer(TokioTimer::new())
            .pool_idle_timeout(Duration::from_secs(10)).pool_max_idle_per_host(32)
            .http1_max_buf_size(8192).retry_canceled_requests(false).build(connector);
        let mut total = 0i64;
        for value in 0..n {
            let body = Bytes::from(value.to_string());
            tokio::time::timeout(Duration::from_secs(5), async {
                let request = hyper::Request::builder().method("POST").uri(uri.clone()).body(Full::new(body.clone())).unwrap();
                let response = client.request(request).await.unwrap();
                assert_eq!(response.status(), 200);
                let header_bytes = 32 + response.headers().iter().map(|(name, value)| name.as_str().len() + value.as_bytes().len() + 4).sum::<usize>();
                assert!(header_bytes <= 8192);
                let response = Limited::new(response.into_body(), 1048576).collect().await.unwrap().to_bytes();
                assert_eq!(response, body);
            }).await.unwrap();
            total = total.checked_add(1).unwrap();
        }
        total
    });
    println!("{total}");
}
'''
