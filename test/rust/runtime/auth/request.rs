use super::{IncomingRequest, tests::limits, wire};
use crate::{
    auth::{
        Claims, Error, Identity, Provider,
        request::{self, Cookie, Origin},
    },
    task,
    value::secret::Secret,
};

fn request(method: &str, headers: &[(&str, &str)]) -> std::io::Result<IncomingRequest> {
    let (parts, body) = headers
        .iter()
        .fold(
            hyper::Request::builder().method(method).uri("/"),
            |builder, &(name, value)| builder.header(name, value),
        )
        .body(bytes::Bytes::new())
        .unwrap()
        .into_parts();
    let head = wire::incoming(parts, &limits(false).check().unwrap())?;
    Ok(IncomingRequest { head, body })
}
#[test]
fn cookie_writes_require_the_configured_origin_and_cannot_mix_bearer() {
    task::execute(true, async {
        let provider =
            Provider::new("accounts".into(), Secret::from_input(vec![42; 32]), 60).unwrap();
        let cookie = Cookie::new("session".into(), "https://example.test").unwrap();
        let claims = Claims {
            subject: "subject".into(),
            session: "session".into(),
            tenant: None,
            site: "admin".into(),
        };
        let header = cookie.issue(&provider, &claims, 100).unwrap();
        let value = std::str::from_utf8(&header.value).unwrap();
        assert!(value.contains("HttpOnly") && value.contains("Secure"));
        let value = value.split(';').next().unwrap();
        let verify = async |_: &Claims| {
            Ok(Identity {
                id: "u".into(),
                user_id: Some(7),
                tenant_id: None,
            })
        };
        assert!(request("GET", &[("cookie", value)]).is_err());
        let read = request("GET", &[("host", "example.test"), ("cookie", value)]).unwrap();
        assert!(
            request::authenticate(&provider, Some(&cookie), &read, "admin", false, 101, verify)
                .await
                .unwrap()
                .is_some()
        );
        for headers in [
            vec![("host", "example.test"), ("cookie", value)],
            vec![
                ("cookie", value),
                ("host", "example.test"),
                ("origin", "https://evil.test"),
            ],
            vec![
                ("cookie", value),
                ("host", "example.test:garbage"),
                ("origin", "https://example.test"),
            ],
            vec![
                ("cookie", value),
                ("host", "example.test"),
                ("origin", "https://example.test"),
                ("origin", "https://example.test"),
            ],
            vec![
                ("host", "example.test"),
                ("cookie", value),
                ("authorization", "Bearer explicit"),
            ],
            vec![
                ("host", "example.test"),
                ("cookie", value),
                ("cookie", value),
            ],
        ] {
            // 畸形 Host 可以在协议入口拒绝；有效头构成的拒绝用例继续进入原认证逻辑。
            let input = match request("POST", &headers) {
                Ok(input) => input,
                Err(error) => {
                    assert!(
                        headers.contains(&("host", "example.test:garbage")),
                        "{error}"
                    );
                    continue;
                }
            };
            assert!(
                request::authenticate(
                    &provider,
                    Some(&cookie),
                    &input,
                    "admin",
                    false,
                    101,
                    async |_| -> Result<Identity, Error> {
                        panic!("invalid request reached project verifier")
                    }
                )
                .await
                .is_err()
            );
        }
        let write = request(
            "POST",
            &[
                ("cookie", value),
                ("host", "EXAMPLE.test:443"),
                ("origin", "https://example.test"),
            ],
        )
        .unwrap();
        assert!(
            request::authenticate(
                &provider,
                Some(&cookie),
                &write,
                "admin",
                false,
                101,
                verify
            )
            .await
            .unwrap()
            .is_some()
        );
        // public 不利用浏览器自动携带的 Cookie 建立身份，显式 Bearer 仍必须验证。
        assert!(
            request::authenticate(
                &provider,
                Some(&cookie),
                &read,
                "admin",
                true,
                101,
                async |_| -> Result<Identity, Error> {
                    panic!("public cookie cannot authenticate")
                }
            )
            .await
            .unwrap()
            .is_none()
        );
        let invalid = request(
            "GET",
            &[
                ("host", "example.test"),
                ("authorization", "Bearer invalid"),
            ],
        )
        .unwrap();
        assert!(
            request::authenticate(
                &provider,
                Some(&cookie),
                &invalid,
                "admin",
                true,
                101,
                verify
            )
            .await
            .is_err()
        );
        assert!(
            std::str::from_utf8(&cookie.clear().value)
                .unwrap()
                .contains("Max-Age=0")
        );
    })
    .unwrap();
    for value in [
        "https://example.test#fragment",
        "https://example.test:bad",
        "https://example.test:0",
        "https://user@example.test",
        "https://example.test/path",
    ] {
        assert!(Origin::parse(value).is_err(), "{value}");
    }
    Origin::parse("http://[::1]:8080")
        .unwrap()
        .check(
            &request(
                "POST",
                &[("origin", "http://[::1]:8080"), ("host", "[::1]:8080")],
            )
            .unwrap()
            .head,
        )
        .unwrap();
}
