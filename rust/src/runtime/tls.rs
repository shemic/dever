//! 证书解析和验证交给 rustls；共享配置不随派生连接修改。
use rustls::{
    ClientConfig, RootCertStore, ServerConfig,
    pki_types::{CertificateDer, PrivateKeyDer, ServerName, pem::PemObject},
};
use std::{fmt, io, sync::Arc};
use tokio::net::TcpStream;
use tokio_rustls::{TlsAcceptor, TlsConnector, client::TlsStream};

#[derive(Clone)]
pub struct ClientTls(Arc<ClientConfig>);
#[derive(Clone)]
pub struct ServerTls(Arc<ServerConfig>);

impl fmt::Debug for ClientTls {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("ClientTls")
    }
}
impl fmt::Debug for ServerTls {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("ServerTls")
    }
}

fn client_config(roots: RootCertStore) -> ClientTls {
    // 清单只启用 ring；由 rustls 复用默认 provider，避免每次配置重复分配。
    let config = ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    ClientTls(Arc::new(config))
}

pub fn system() -> ClientTls {
    client_config(RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    })
}

#[inline]
pub fn client(pem: &[u8]) -> io::Result<ClientTls> {
    let mut roots = RootCertStore::empty();
    for certificate in CertificateDer::pem_slice_iter(pem) {
        roots
            .add(certificate.map_err(pem_error)?)
            .map_err(invalid)?;
    }
    if roots.is_empty() {
        return Err(invalid("TLS CA bundle is empty"));
    }
    Ok(client_config(roots))
}

pub fn server(cert_pem: &[u8], key_pem: &[u8]) -> io::Result<ServerTls> {
    let certificates = CertificateDer::pem_slice_iter(cert_pem)
        .collect::<Result<Vec<_>, _>>()
        .map_err(pem_error)?;
    let mut keys = PrivateKeyDer::pem_slice_iter(key_pem);
    let key = keys
        .next()
        .ok_or_else(|| invalid("TLS private key is missing"))?
        .map_err(pem_error)?;
    if keys.next().transpose().map_err(pem_error)?.is_some() {
        return Err(invalid("TLS server requires one private key"));
    }
    let config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certificates, key)
        .map_err(invalid)?;
    Ok(ServerTls(Arc::new(config)))
}

impl ClientTls {
    #[cfg(feature = "postgres")]
    pub(crate) fn postgres(&self) -> tokio_postgres_rustls::MakeRustlsConnect {
        tokio_postgres_rustls::MakeRustlsConnect::new(self.0.as_ref().clone())
    }

    pub async fn connect(
        &self,
        host: &str,
        stream: TcpStream,
        http2: bool,
    ) -> io::Result<TlsStream<TcpStream>> {
        let name = ServerName::try_from(host.to_owned()).map_err(invalid)?;
        // tokio-rustls 为单次握手设置 ALPN，直接共享原配置。
        let stream = TlsConnector::from(self.0.clone())
            .with_alpn(vec![protocol(http2).to_vec()])
            .connect(name, stream)
            .await?;
        if http2 && stream.get_ref().1.alpn_protocol() != Some(b"h2") {
            return Err(invalid(
                "TLS peer did not negotiate the requested HTTP protocol",
            ));
        }
        Ok(stream)
    }
}

impl ServerTls {
    pub fn acceptor(&self, http2: bool) -> TlsAcceptor {
        let mut config = self.0.as_ref().clone();
        config.alpn_protocols = vec![protocol(http2).to_vec()];
        TlsAcceptor::from(Arc::new(config))
    }
}

fn protocol(http2: bool) -> &'static [u8] {
    if http2 { b"h2" } else { b"http/1.1" }
}
fn invalid(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, error)
}

fn pem_error(error: rustls::pki_types::pem::Error) -> io::Error {
    use rustls::pki_types::pem::Error;
    // 这两个库错误携带输入行；保留失败种类，避免把私钥文本交给调用方。
    match error {
        Error::MissingSectionEnd { .. } => invalid("TLS PEM is missing a section end marker"),
        Error::IllegalSectionStart { .. } => invalid("TLS PEM has an illegal section start"),
        error => invalid(error),
    }
}
