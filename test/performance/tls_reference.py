"""反复解析同一 CA 并构造客户端配置；握手行为另由真实连接测试验证。"""


def source(language):
    if language == 'dever':
        return '''setting ca_pem: Text
configured(ca: Bytes) (out: Int) {
  config = dever.tls.client(ca)
  out = 1
}
loop configure(ca: Bytes, n: Int) (out: Int)
| each value in range(0, n) | result |
| out | sum configured(ca) |
measure(n: Int) (out: Int) { out = configure(dever.bytes.fromText(ca_pem), n) }
cmd bench = measure
'''
    if language == 'rust':
        return '''use rustls::{ClientConfig, RootCertStore, pki_types::{CertificateDer, pem::PemObject}};
use std::sync::Arc;
use serde::Deserialize;
#[derive(Deserialize)] #[serde(deny_unknown_fields)] struct Root { module: Module }
#[derive(Deserialize)] #[serde(deny_unknown_fields)] struct Module { main: Domain }
#[derive(Deserialize)] #[serde(deny_unknown_fields)] struct Domain { main: Settings }
#[derive(Deserialize)] #[serde(deny_unknown_fields)] struct Settings { ca_pem: String }
fn main() {
    let n: i64 = std::env::args().nth(1).unwrap().parse().unwrap();
    let data = std::fs::read(std::env::args().nth(2).unwrap()).unwrap();
    let input: Root = serde_json::from_slice(&data).unwrap();
    let ca = input.module.main.main.ca_pem.as_bytes();
    let mut total = 0i64;
    for _ in 0..n {
        let mut roots = RootCertStore::empty();
        for certificate in CertificateDer::pem_slice_iter(ca) {
            roots.add(certificate.unwrap()).unwrap();
        }
        assert!(!roots.is_empty());
        let config = ClientConfig::builder()
            .with_root_certificates(roots).with_no_client_auth();
        let _config = Arc::new(config);
        total = total.checked_add(1).unwrap();
    }
    println!("{total}");
}
'''
    return '''package main
import ("crypto/tls"; "crypto/x509"; "encoding/json"; "fmt"; "os"; "strconv"; "bytes")
type Settings struct { CaPem string `json:"ca_pem"` }
type Domain struct { Main Settings }
type Module struct { Main Domain }
type Root struct { Module Module }
func main() {
    n, err := strconv.ParseInt(os.Args[1], 10, 64); if err != nil { panic(err) }
    data, err := os.ReadFile(os.Args[2]); if err != nil { panic(err) }
    var input Root
    decoder := json.NewDecoder(bytes.NewReader(data)); decoder.DisallowUnknownFields()
    if err := decoder.Decode(&input); err != nil { panic(err) }
    ca := []byte(input.Module.Main.Main.CaPem)
    total := int64(0)
    for i := int64(0); i < n; i++ {
        roots := x509.NewCertPool()
        if !roots.AppendCertsFromPEM(ca) { panic("invalid CA") }
        config := &tls.Config{RootCAs: roots, ClientSessionCache: tls.NewLRUClientSessionCache(256)}
        if config.RootCAs == nil { panic("missing roots") }
        next := total + 1; if next < total { panic("count overflow") }; total = next
    }
    fmt.Println(total)
}
'''
