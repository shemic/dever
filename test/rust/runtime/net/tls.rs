use dever_runtime::{task, tls};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

const ROOT: &[u8] = include_bytes!("../../../fixtures/tls/root.pem");
const CERT: &[u8] = include_bytes!("../../../fixtures/tls/server.pem");
const KEY: &[u8] = include_bytes!("../../../fixtures/tls/server-key.pem");

#[test]
fn certificates_hostname_and_protocol_are_verified_on_real_connections() {
    task::execute(true, async {
        let server = tls::server(CERT, KEY).unwrap();
        let client = tls::client(ROOT).unwrap();
        for http2 in [false, true] {
            for (config, name, requested, valid) in [
                (client.clone(), "localhost", http2, true),
                (client.clone(), "wrong.test", http2, false),
                (tls::system(), "localhost", http2, false),
                (client.clone(), "localhost", !http2, false),
                (client.clone(), "localhost", http2, true),
            ] {
                let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
                let address = listener.local_addr().unwrap();
                let acceptor = server.acceptor(http2);
                let peer = tokio::spawn(async move {
                    let (socket, _) = listener.accept().await.unwrap();
                    if let Ok(mut stream) = acceptor.accept(socket).await {
                        let mut data = [0; 4];
                        if stream.read_exact(&mut data).await.is_ok() {
                            assert_eq!(&data, b"ping");
                            stream.write_all(b"pong").await.unwrap();
                        }
                    }
                });
                let socket = TcpStream::connect(address).await.unwrap();
                let connection = config.connect(name, socket, requested).await;
                assert_eq!(connection.is_ok(), valid, "{name}: {connection:?}");
                if let Ok(mut stream) = connection {
                    stream.write_all(b"ping").await.unwrap();
                    let mut data = [0; 4];
                    stream.read_exact(&mut data).await.unwrap();
                    assert_eq!(&data, b"pong");
                }
                peer.await.unwrap();
            }
        }
    })
    .unwrap();
}

#[test]
fn configuration_errors_preserve_causes_without_echoing_key_material() {
    assert!(
        tls::client(b"private-input")
            .unwrap_err()
            .to_string()
            .contains("empty")
    );
    let missing = tls::server(CERT, b"private-key-input")
        .unwrap_err()
        .to_string();
    assert!(missing.contains("missing"));
    assert!(!missing.contains("private-key-input"));
    for key in [
        "-----BEGIN PRIVATE_DO_NOT_ECHO",
        "-----BEGIN PRIVATE_DO_NOT_ECHO-----\n",
    ] {
        let message = tls::server(CERT, key.as_bytes()).unwrap_err().to_string();
        assert!(message.contains("section"), "{message}");
        assert!(!message.contains("PRIVATE_DO_NOT_ECHO"), "{message}");
    }
    assert!(tls::server(ROOT, KEY).is_err());
    assert!(tls::server(b"", KEY).is_err());
    let mut duplicate = KEY.to_vec();
    duplicate.extend_from_slice(KEY);
    assert!(
        tls::server(CERT, &duplicate)
            .unwrap_err()
            .to_string()
            .contains("one private key")
    );
    assert!(tls::client(b"-----BEGIN CERTIFICATE-----\n%%%%\n-----END CERTIFICATE-----").is_err());
    assert_eq!(
        format!("{:?}", tls::server(CERT, KEY).unwrap()),
        "ServerTls"
    );
    assert_eq!(format!("{:?}", tls::client(ROOT).unwrap()), "ClientTls");
}
