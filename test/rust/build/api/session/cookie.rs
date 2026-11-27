use super::*;

#[test]
fn cookies_use_real_http_preserve_secrets_and_only_send_after_success() {
    let root = project(
        "api-general-cookie",
        r#"
flow read(name:Text) (out:Text?)
| step | kind | do |
| out | calc | dever.api.cookie(name) |
flow readSecret(name:Text) (present:Bool)
| step | kind | do |
| value | calc | dever.api.secretCookie(name) |
| present | calc | value!=null |
flow write(name:Text,value:Text,options:dever.api.CookieOptions,accept:Bool) ()
| step | kind | do |
| - | calc | dever.api.setCookie(name,value,options) |
| - | check | accept else Conflict |
flow writeSecret(value:Secret,options:dever.api.CookieOptions) ()
| step | kind | do |
| - | calc | dever.api.setSecretCookie("private",value,options) |
flow defaults() ()
| step | kind | do |
| - | calc | dever.api.setCookie("defaults","yes",dever.api.secureCookieOptions()) |
"#,
        "public get read=app.read
public get secret=app.readSecret
public post write=app.write
public post private=app.writeSecret
public post defaults=app.defaults",
    );
    let (path, port, mut settings) = config(&root);
    settings["sites"]["front"]["origin"] = serde_json::json!("http://localhost");
    fs::write(&path, settings.to_string()).unwrap();
    let (loaded, program) = analyze(&root);
    let artifact = build::build(&loaded, &program, "main", Profile::Dev, None).unwrap();
    let server = Server::start(&artifact.binary, &path, port);
    let route = "/demo/service/front/main";
    let headers = "Content-Type: application/json\r\nOrigin: http://localhost\r\n";
    let options = serde_json::json!({"path":"/","domain":null,"same_site":"Lax","secure":true,"http_only":true,"max_age":60});
    let write =
        |name: &str, value: &str, options: &serde_json::Value, accept: bool, headers: &str| {
            server.response(
                "POST",
                &format!("{route}/write"),
                &serde_json::json!({"name":name,"value":value,"options":options,"accept":accept})
                    .to_string(),
                headers,
            )
        };
    let (status, _, head) = write("label", "中文; + %", &options, true, headers);
    assert_eq!(status, 200, "{head}");
    let cookie = head
        .lines()
        .find_map(|line| line.strip_prefix("set-cookie: "))
        .unwrap();
    assert!(
        cookie.contains("HttpOnly")
            && cookie.contains("SameSite=Lax")
            && cookie.contains("Max-Age=60")
    );
    let sent = format!("Cookie: {}\r\n", cookie.split(';').next().unwrap());
    let read = server.call("GET", &format!("{route}/read?name=label"), "", &sent);
    assert_eq!(read.0, 200);
    assert_eq!(read.1["data"], "中文; + %");
    assert!(
        server
            .call("GET", &format!("{route}/read?name=missing"), "", &sent)
            .1["data"]
            .is_null()
    );
    let failed = write("label", "discarded", &options, false, headers);
    assert_eq!(failed.0, 409);
    assert!(!failed.2.contains("set-cookie"));
    for header in [
        "Content-Type: application/json\r\n",
        "Content-Type: application/json\r\nOrigin: http://attacker.invalid\r\n",
    ] {
        assert_eq!(write("label", "x", &options, true, header).0, 403);
    }
    assert_eq!(write("label", "v1.secret", &options, true, headers).0, 403);
    assert_eq!(write("bad=name", "x", &options, true, headers).0, 400);
    assert_eq!(
        write("label", &"x".repeat(17000), &options, true, headers).0,
        400
    );
    for (field, value) in [
        ("path", serde_json::json!("/;Secure")),
        ("domain", serde_json::json!("example.test:8080")),
        ("max_age", serde_json::json!(-1)),
    ] {
        let mut changed = options.clone();
        changed[field] = value;
        assert_eq!(write("label", "x", &changed, true, headers).0, 400);
    }
    let mut insecure = options.clone();
    insecure["secure"] = serde_json::json!(false);
    assert_eq!(write("__Secure-name", "x", &insecure, true, headers).0, 403);
    insecure["same_site"] = serde_json::json!("None");
    assert_eq!(write("label", "x", &insecure, true, headers).0, 403);
    let mut domain = options.clone();
    domain["domain"] = serde_json::json!("localhost");
    assert_eq!(write("__Host-name", "x", &domain, true, headers).0, 403);
    let private = |options: &serde_json::Value| {
        server.response(
            "POST",
            &format!("{route}/private"),
            &serde_json::json!({"value":"secret-value","options":options}).to_string(),
            headers,
        )
    };
    assert_eq!(private(&insecure).0, 403);
    let secret = private(&options);
    assert_eq!(secret.0, 200, "{}", secret.2);
    let secret_header = secret
        .2
        .lines()
        .find_map(|line| line.strip_prefix("set-cookie: "))
        .unwrap();
    assert!(!secret_header.contains("secret-value"));
    let sent = format!("Cookie: {}\r\n", secret_header.split(';').next().unwrap());
    assert_eq!(
        server
            .call("GET", &format!("{route}/secret?name=private"), "", &sent)
            .1["data"],
        true
    );
    assert_eq!(
        server
            .call("GET", &format!("{route}/read?name=private"), "", &sent)
            .0,
        403
    );
    for value in [
        "private=plain",
        "private=v1.%%%",
        "private=v1.eA;private=v1.eQ",
    ] {
        assert_eq!(
            server
                .call(
                    "GET",
                    &format!("{route}/secret?name=private"),
                    "",
                    &format!("Cookie: {value}\r\n")
                )
                .0,
            400
        );
    }
    assert_eq!(
        server
            .response("POST", &format!("{route}/defaults"), "{}", headers)
            .0,
        200
    );
    server.stop();
}
