use super::*;

#[test]
fn streaming_boundaries_do_not_hide_network_effects_or_discard_failures() {
    for (index, source) in [
        "flow bad(client: dever.system.HttpClient, body: AsyncStream<dever.io.ReadEvent>) ()\n| step | kind | do |\n| response | flow | dever.http.openStream(client, dever.http.StreamRequest { method = \"POST\", target = \"/upload\", headers = [], body = body }) |\n| - | calc | close(response.body) |",
        "bad(socket: dever.system.WebSocket) (state: dever.websocket.ReceiveState) { state = dever.websocket.receive(socket) }",
        "flow bad(socket: dever.system.WebSocket) ()\n| step | kind | do |\n| ignored | flow | result(dever.websocket.receive(socket)) |",
        "loop bad(events: AsyncStream<dever.websocket.MessageEvent>) (count: Int)\n| each event in events | result |\n| count | count |",
        "same(left: dever.system.WebSocket, right: dever.system.WebSocket) (out: Bool) { out = left == right }",
    ].iter().enumerate() {
        let path = directory(&format!("streaming-boundary-{index}")).join("app.dever");
        fs::write(&path, source).unwrap();
        let project = Project::load(&path).unwrap();
        assert!(project.diagnostics.is_empty(), "{:?}", project.diagnostics);
        let diagnostics = program::analyze(&project.declarations, &project.modules).diagnostics;
        assert!(diagnostics.iter().any(|error| matches!(error.code, "C005" | "C012" | "C013")), "{index}: {diagnostics:?}");
    }
}

#[test]
fn http_pool_is_a_shared_network_resource_with_explicit_effects() {
    let (project, program) = checked(
        include_str!("../../native/http_pool.dever"),
        "http-pool-effects",
    );
    assert!(program.uses_http() && program.uses_network());
    let open = program
        .functions
        .iter()
        .find(|f| f.signature.name == "main.main.app.open")
        .unwrap();
    assert!(open.effects.network && open.effects.tasks && open.effects.suspends);
    let kind = &open.signature.outputs[0].kind;
    assert_eq!(*kind, dever::compiler::model::Type::HttpClient);
    assert!(!program.comparable(kind));
    let fetch = program
        .functions
        .iter()
        .find(|f| f.signature.name == "main.main.app.fetch")
        .unwrap();
    assert!(fetch.effects.network && fetch.effects.suspends && !fetch.effects.tasks);
    let index =
        dever::compiler::inspect::analyze(&project, Some("main.main.app.fetch"), 1, true).unwrap();
    let text = serde_json::to_string(&index).unwrap();
    assert!(text.contains("dever.http.app.request") && text.contains("挂起"));
    let download = program
        .functions
        .iter()
        .find(|f| f.signature.name == "main.main.app.download")
        .unwrap();
    assert!(download.effects.network && download.effects.suspends && download.effects.stream);
    let index =
        dever::compiler::inspect::analyze(&project, Some("main.main.app.download"), 1, true)
            .unwrap();
    let text = serde_json::to_string(&index).unwrap();
    assert!(text.contains("dever.http.app.open") && text.contains("挂起"));
    let path = directory("http-download-unhandled-body").join("app.dever");
    fs::write(&path, "loop bad(body: AsyncStream<dever.io.ReadEvent>) (count: Int)\n| each event in body | result |\n| count | count |\n").unwrap();
    let project = Project::load(&path).unwrap();
    assert!(project.diagnostics.is_empty(), "{:?}", project.diagnostics);
    let errors = program::analyze(&project.declarations, &project.modules).diagnostics;
    assert!(errors.iter().any(|e| e.code == "C012"), "{errors:?}");
}

#[test]
fn http_server_binds_handlers_preserves_effects_and_rejects_unsafe_callbacks() {
    let source = include_str!("../../native/http_server.dever");
    let (project, program) = checked(source, "http-server-effects");
    let start = program
        .functions
        .iter()
        .find(|f| f.signature.name == "main.main.app.startTasks")
        .unwrap();
    assert!(
        start.effects.network
            && start.effects.tasks
            && start.effects.suspends
            && start.effects.clock
    );
    assert!(!start.effects.blocking);
    let (_, streaming) = checked(
        &format!(
            "{source}\nloop firstTick(ticks: AsyncStream<Int>) (tick: Int?)\n| each value in ticks | result |\n| tick | first value |\nflow streamRoute(request: dever.http.Request) (response: dever.http.Response)\n| step | kind | do |\n| ticks | flow | dever.task.ticks(1) |\n| tick | loop | firstTick(ticks) |\n| response | calc | echo(request) |\nflow streamServer(listener: dever.system.Listener) ()\n| step | kind | do |\n| - | flow | dever.http.serve(streamRoute, listener, dever.http.defaultLimits()) |"
        ),
        "http-stream-handler-effects",
    );
    assert!(
        streaming
            .functions
            .iter()
            .find(|f| f.signature.name == "main.main.app.streamServer")
            .unwrap()
            .effects
            .stream
    );
    let config = program
        .functions
        .iter()
        .find(|f| f.signature.name == "main.main.app.startConfig")
        .unwrap();
    assert!(config.uses_settings);
    let start_failure = program
        .functions
        .iter()
        .find(|f| f.signature.name == "main.main.app.startFailure")
        .unwrap();
    assert!(
        start_failure
            .failures
            .iter()
            .all(|error| !matches!(error, dever::compiler::model::Failure::Api(_)))
    );
    let index =
        dever::compiler::inspect::analyze(&project, Some("main.main.app.startTasks"), 2, true)
            .unwrap();
    let index = serde_json::to_string(&index).unwrap();
    assert!(
        index.contains("请求处理")
            && index.contains("main.main.app.scheduledRoute")
            && index.contains("监听器关闭")
    );
    for (index, route) in [
        "bad(request: dever.http.Request) (out: dever.http.Response) { out = echo(request) }",
        "bad(request: Text) (response: dever.http.Response) { response = dever.http.Response { status = 200, headers = [], body = dever.bytes.fromText(request) } }",
        "flow bad(request: dever.http.Request) (response: dever.http.Response)\n| step | kind | do |\n| - | flow | dever.io.println(request.target) |\n| response | calc | echo(request) |",
        "flow bad(request: dever.http.Request) (response: dever.http.Response)\n| step | kind | do |\n| - | calc | blocking(dever.io.println(request.target)) |\n| response | calc | echo(request) |",
        "flow bad(request: dever.http.Request) (response: dever.http.Response)\n| step | kind | do |\n| file | flow | dever.io.open(request.target) |
| - | flow | dever.io.close(file) |\n| response | calc | echo(request) |",
    ].iter().enumerate() {
        let path = directory(&format!("http-invalid-handler-{index}")).join("app.dever");
        fs::write(&path, format!("{source}\n{route}\nflow badServer(listener: dever.system.Listener) ()\n| step | kind | do |\n| - | flow | dever.http.serve(bad, listener, dever.http.defaultLimits()) |\n")).unwrap();
        let project = Project::load(&path).unwrap();
        assert!(project.diagnostics.is_empty(), "{:?}", project.diagnostics);
        let errors = program::analyze(&project.declarations, &project.modules).diagnostics;
        assert!(errors.iter().any(|e| matches!(e.code, "C005" | "C013")), "{index}: {errors:?}");
    }
}

#[test]
fn http_send_keeps_network_effects_failures_and_navigation() {
    let (_, plain) = checked("main() (out: Int) { out = 1 }", "without-http");
    assert!(!plain.uses_http());
    let (project, program) = checked(include_str!("../../native/http.dever"), "http-send");
    assert!(program.uses_http());
    let fetch = program
        .functions
        .iter()
        .find(|f| f.signature.name == "main.main.app.fetch")
        .unwrap();
    assert!(fetch.effects.network && fetch.effects.suspends && !fetch.effects.blocking);
    let index =
        dever::compiler::inspect::analyze(&project, Some("main.main.app.fetch"), 1, true).unwrap();
    assert!(
        serde_json::to_string(&index)
            .unwrap()
            .contains("dever.http.app.send")
    );
    for (index, source) in [
        "bad(request: dever.http.Request) (out: dever.http.Response) { out = dever.http.send(\"127.0.0.1\", 80, request, dever.http.defaultLimits()) }",
        "flow bad(request: dever.http.Request) ()\n| step | kind | do |\n| ignored | flow | result(dever.http.send(\"127.0.0.1\", 80, request, dever.http.defaultLimits())) |",
    ].iter().enumerate() {
        let path = directory(&format!("invalid-http-{index}")).join("app.dever");
        fs::write(&path, source).unwrap();
        let project = Project::load(&path).unwrap();
        assert!(project.diagnostics.is_empty(), "{:?}", project.diagnostics);
        assert!(!program::analyze(&project.declarations, &project.modules).diagnostics.is_empty(), "{source}");
    }
}

#[test]
fn tls_configuration_is_pure_shared_opaque_and_navigable() {
    let (_, plain) = checked("main() (out: Int) { out = 1 }", "without-tls");
    assert!(!plain.uses_tls());
    let (_, typed) = checked(
        "type Config { tls: dever.system.ClientTls? }",
        "tls-type-only",
    );
    assert!(typed.uses_tls());
    let (project, program) = checked(include_str!("../../native/tls.dever"), "tls-config");
    assert!(program.uses_tls());
    for name in ["clientTls", "serverTls", "defaultTls"] {
        let function = program
            .functions
            .iter()
            .find(|f| f.signature.name == format!("main.main.app.{name}"))
            .unwrap();
        assert!(
            !function.effects.network && !function.effects.suspends && !function.effects.blocking
        );
    }
    let index =
        dever::compiler::inspect::analyze(&project, Some("main.main.app.clientTls"), 1, true)
            .unwrap();
    assert!(
        serde_json::to_string(&index)
            .unwrap()
            .contains("dever.tls.app.client")
    );
    for (index, source) in [
        "same(a: dever.system.ClientTls, b: dever.system.ClientTls) (out: Bool) { out = a == b }",
        "setting config: dever.system.ClientTls\nmain() (out: Int) { out = 1 }",
        "type Config { tls: dever.system.ServerTls }\nencode(value: Config) (out: Json) { out = dever.json.encode(value) }",
        "main() (out: dever.system.ClientTls) { out = dever.tls.system() }\ncmd config = main",
        "ignore(ca: Bytes) () { ignored = result(dever.tls.client(ca)) }",
    ].iter().enumerate() {
        let path = directory(&format!("invalid-tls-{index}")).join("app.dever");
        fs::write(&path, source).unwrap();
        let project = Project::load(&path).unwrap();
        assert!(project.diagnostics.is_empty(), "{:?}", project.diagnostics);
        assert!(!program::analyze(&project.declarations, &project.modules).diagnostics.is_empty(), "{source}");
    }
}

#[test]
fn network_effects_resources_and_source_navigation_follow_calls() {
    let (_, plain) = checked("main() (out: Int) { out = 1 }", "without-network-driver");
    assert!(!plain.uses_network());
    let (_, typed) = checked(
        "type Holder { socket: dever.system.Socket? }\nmain() (out: Int) { out = 1 }",
        "network-type-only",
    );
    assert!(typed.uses_network());
    let (_, minimal) = checked(
        "flow disconnect(socket: dever.system.Socket) ()\n| step | kind | do |\n| - | flow | dever.net.close(socket) |",
        "network-transitive-library",
    );
    assert!(
        minimal
            .definitions
            .iter()
            .any(|value| value.name == "dever.io.app.CloseResult")
    );
    let (project, program) = checked(include_str!("../../native/net.dever"), "network-effects");
    for name in ["roundTrip", "dialTimed", "readSome", "send"] {
        let function = program
            .functions
            .iter()
            .find(|f| f.signature.name == format!("main.main.app.{name}"))
            .unwrap();
        assert!(
            function.effects.network && function.effects.suspends && !function.effects.blocking,
            "{name}"
        );
    }
    let path = project.sources[0].path.to_str().unwrap();
    success(cli(&["fmt", path]));
    success(cli(&["fmt", path, "--check"]));
    let index =
        dever::compiler::inspect::analyze(&project, Some("main.main.app.roundTrip"), 1, true)
            .unwrap();
    let index = serde_json::to_string(&index).unwrap();
    for name in [
        "listen",
        "port",
        "connect",
        "accept",
        "chunks",
        "close",
        "closeListener",
    ] {
        assert!(index.contains(&format!("dever.net.app.{name}")), "{name}");
    }
}

#[test]
fn network_cannot_escape_effects_wire_or_error_obligations() {
    for (index, source) in [
        "bad(socket: dever.system.Socket) () { dever.net.close(socket) }",
        "flow bad(socket: dever.system.Socket) ()\n| step | kind | do |\n| - | calc | parallel(dever.net.close(socket)) |",
        "flow bad(host: Text) (out: dever.system.Listener)\n| step | kind | do |\n| out | flow | dever.net.listen(host, 0) |\ncmd bad = bad",
        "same(a: dever.system.Socket, b: dever.system.Socket) (out: Bool) { out = a == b }",
        "type Box { value: dever.system.Listener }\nserialize(value: Box) (out: Json) { out = dever.json.encode(value) }",
        "flow bad(listener: dever.system.Listener) ()\n| step | kind | do |\n| events | flow | dever.net.connections(listener) |",
        "flow bad(socket: dever.system.Socket) (out: dever.io.ReadState)\n| step | kind | do |\n| out | flow | dever.net.read(socket, length(dever.process.arguments())) |",
    ].iter().enumerate() {
        let path = directory(&format!("invalid-network-{index}")).join("app.dever");
        fs::write(&path, source).unwrap();
        let project = Project::load(&path).unwrap();
        assert!(project.diagnostics.is_empty(), "{:?}", project.diagnostics);
        let errors = program::analyze(&project.declarations, &project.modules).diagnostics;
        assert!(!errors.is_empty(), "{index}: {source}");
    }
}

#[test]
fn process_arguments_are_explicit_effects_with_bundled_navigation() {
    let (project, program) = checked(
        include_str!("../../native/arguments.dever"),
        "arguments-effects",
    );
    let read = program
        .functions
        .iter()
        .find(|f| f.signature.name == "main.main.app.readArgs")
        .unwrap();
    assert!(read.effects.process && !read.effects.blocking && !read.effects.suspends);
    let index =
        dever::compiler::inspect::analyze(&project, Some("main.main.app.readArgs"), 1, true)
            .unwrap();
    assert!(
        serde_json::to_string(&index)
            .unwrap()
            .contains("dever.process.app.arguments")
    );
}

#[test]
fn stdout_has_an_explicit_blocking_output_effect_and_real_navigation() {
    let (project, program) = checked(include_str!("../../native/stdout.dever"), "stdout-effects");
    let print = program
        .functions
        .iter()
        .find(|f| f.signature.name == "main.main.app.printLine")
        .unwrap();
    assert!(print.effects.output && print.effects.blocking && !print.effects.file);
    let offload = program
        .functions
        .iter()
        .find(|f| f.signature.name == "main.main.app.offload")
        .unwrap();
    assert!(offload.effects.output && offload.effects.suspends && !offload.effects.blocking);
    let index =
        dever::compiler::inspect::analyze(&project, Some("main.main.app.printLine"), 1, true)
            .unwrap();
    assert!(
        serde_json::to_string(&index)
            .unwrap()
            .contains("dever.io.app.println")
    );
}

#[test]
fn file_effects_and_workflow_navigation_follow_the_real_bundled_functions() {
    let (project, program) = checked(include_str!("../../native/file.dever"), "file-effects");
    let read = program
        .functions
        .iter()
        .find(|f| f.signature.name == "main.main.app.readSome")
        .unwrap();
    assert!(read.effects.file && read.effects.blocking && !read.effects.suspends);
    let offload = program
        .functions
        .iter()
        .find(|f| f.signature.name == "main.main.app.offload")
        .unwrap();
    assert!(offload.effects.tasks && offload.effects.suspends && !offload.effects.blocking);
    let path = project.sources[0].path.to_str().unwrap();
    success(cli(&["fmt", path]));
    success(cli(&["fmt", path, "--check"]));
    let index = dever::compiler::inspect::analyze(&project, Some("main.main.app.offload"), 2, true)
        .unwrap();
    let text = serde_json::to_string(&index).unwrap();
    assert!(text.contains("线程池执行同步阻塞调用") && text.contains("dever.io.app.read"));
}

#[test]
fn files_cannot_bypass_effects_resource_comparison_or_wire_boundaries() {
    let cases = [
        "bad() (out: List<Text>) { out = dever.process.arguments() }",
        "flow bad() (out: List<Text>)\n| step | kind | do |\n| out | calc | parallel(dever.process.arguments()) |",
        "bad(text: Text) () { dever.io.println(text) }",
        "flow bad(text: Text) ()\n| step | kind | do |\n| - | flow | dever.time.sleep(0) |\n| - | flow | dever.io.println(text) |",
        "flow bad(text: Text) ()\n| step | kind | do |\n| - | calc | parallel(dever.io.println(text)) |",
        "bad(path: Text) (out: dever.system.File) { out = dever.io.open(path) }",
        "flow bad(path: Text) (out: dever.io.ReadState)\n| step | kind | do |\n| out | flow | dever.io.read(dever.io.open(path), 1) |",
        "flow bad(path: Text) (out: dever.system.File)\n| step | kind | do |\n| - | flow | dever.time.sleep(0) |\n| out | flow | dever.io.open(path) |",
        "flow bad(path: Text) (out: dever.system.File)\n| step | kind | do |\n| out | calc | parallel(dever.io.open(path)) |",
        "flow bad(path: Text) (out: dever.system.File)\n| step | kind | do |\n| out | flow | dever.io.open(path) |\ncmd bad = bad",
        "type Holder { file: dever.system.File }\nflow bad(file: dever.system.File) (out: Text)\n| step | kind | do |\n| out | calc | dever.json.encode(Holder { file = file }) |",
        "same(left: dever.system.File, right: dever.system.File) (out: Bool) { out = left == right }",
        "type Holder { file: dever.system.File }\nsame(left: Holder, right: Holder) (out: Bool) { out = left == right }",
    ];
    for (index, source) in cases.iter().enumerate() {
        let path = directory(&format!("invalid-file-{index}")).join("app.dever");
        fs::write(&path, source).unwrap();
        let project = Project::load(&path).unwrap();
        assert!(project.diagnostics.is_empty(), "{:?}", project.diagnostics);
        let errors = program::analyze(&project.declarations, &project.modules).diagnostics;
        assert!(!errors.is_empty(), "{index}: {source}");
    }
}
