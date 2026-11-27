use super::*;

#[test]
fn channels_reject_hidden_effects_wrong_payloads_and_wire_escape() {
    let cases = [
        "bad() (out: Channel<Int>) { out = channel<Int>(1) }",
        "flow bad() ()\n| step | kind | do |\n| - | calc | send(channel<Int>(1), 1) |",
        "flow bad(channel: Channel<Int>) ()\n| step | kind | do |\n| - | calc | send(channel, true) |",
        "flow bad() (out: Int?)\n| step | kind | do |\n| out | calc | receive(1) |",
        "flow bad() ()\n| step | kind | do |\n| - | calc | close(1) |",
        "bad(a: Channel<Int>, b: Channel<Int>) (out: Bool) { out = a == b }",
        "type Box { value: Channel<Int> }\nbad(a: Box, b: Box) (out: Bool) { out = a == b }",
        "bad(a: List<Channel<Int>>, b: Channel<Int>) (out: Bool) { out = contains(a, b) }",
        "flow bad() (out: Channel<Int>)\n| step | kind | do |\n| out | calc | channel<Int>(1) |\ncmd bad = bad",
        "flow bad(channel: Channel<Int>) ()\n| step | kind | do |\n| - | calc | close(channel) |\ncmd bad = bad",
        "type Outcome { Ok, error Bad }\nflow bad(channel: Channel<Outcome>) ()\n| step | kind | do |\n| error | calc | Outcome.Bad |\n| - | calc | send(channel, error) |",
        "rule bad(input: Int) (out: Channel<Int>)\n| input | out |\n| - | channel<Int>(1) |",
    ];
    for (index, source) in cases.iter().enumerate() {
        let path = directory(&format!("channel-invalid-{index}")).join("app.dever");
        fs::write(&path, source).unwrap();
        let project = Project::load(&path).unwrap();
        assert!(
            project.diagnostics.is_empty(),
            "{index}: {:?}",
            project.diagnostics
        );
        let error = program::check(&project.declarations, &project.modules)
            .err()
            .expect(source);
        assert!(
            matches!(error.code, "C005" | "C012" | "C013" | "C014"),
            "{index}: {error:?}"
        );
    }
}

#[test]
fn channels_format_and_show_queue_close_and_cancel_in_workflows() {
    let (project, program) = checked(include_str!("../../native/channel.dever"), "channel-docs");
    let entry = program
        .functions
        .iter()
        .find(|f| f.signature.source_name.ends_with(".produce"))
        .unwrap();
    assert!(entry.effects.channel && entry.effects.suspends && !entry.effects.tasks);
    let path = project.sources[0].path.to_str().unwrap();
    success(cli(&["fmt", path]));
    success(cli(&["fmt", path, "--check"]));
    success(cli(&["check", path]));
    let index = dever::compiler::inspect::analyze(&project, Some("main.main.app.produce"), 1, true)
        .unwrap();
    let text = serde_json::to_string(&index).unwrap();
    assert!(text.contains("等待空位，移交消息") && text.contains("关闭通道并唤醒等待者"));
}
