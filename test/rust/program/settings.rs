use super::*;

#[test]
fn settings_reject_unbounded_shapes_and_preserve_proven_ranges() {
    for kind in ["Map<Text, Int>", "Bytes", "Json", "Result"] {
        rejected(
            &format!("type Result {{ Ready, error Failed }}\nsetting value: {kind}"),
            "C005",
            "setting",
        );
    }
    rejected(
        "setting value: handler(x: Int) (y: Int)",
        "C005",
        "handler is only allowed",
    );
    rejected(
        "type Value { Data(value: Text) }\nsetting value: Value",
        "C005",
        "setting",
    );
    rejected("setting lower: Int >= 20 and <= 1", "C008", "range");
    rejected(
        "setting value: Int >= 1\nf() (out: Int >= 2) { out = value }",
        "C008",
        "cannot prove",
    );
    rejected(
        "setting value: Int >= 1\nf() () { check value >= 1 else Invalid }",
        "C012",
        "already guaranteed",
    );
    check("setting value: Int >= 1\nf() (out: Int >= 1) { out = value }").unwrap();
}

#[test]
fn secret_cannot_be_compared_converted_or_output_through_containers() {
    for source in [
        "f(left: Secret, right: Secret) (out: Bool) { out = left == right }",
        "type Box { key: Secret }\nf(left: Box, right: Box) (out: Bool) { out = left != right }",
        "f(left: List<Secret>, right: List<Secret>) (out: Bool) { out = left == right }",
        "f(values: List<Secret>, item: Secret) (out: Bool) { out = contains(values, item) }",
        "type Token { Ready(key: Secret), Missing }\nf(left: Token, right: Token) (out: Bool) { out = left == right }",
        "parts(value: Secret) (key: Secret, count: Int) { key = value\ncount = 1 }\nf(left: Secret, right: Secret) (out: Bool) { out = parts(left) == parts(right) }",
    ] {
        rejected(source, "C005", "Secret cannot be compared");
    }
    for kind in ["Secret", "Secret?", "List<Secret>", "Box"] {
        rejected(
            &format!(
                "type Box {{ value: Secret }}\nf(value: {kind}) (out: {kind}) {{ out = value }}\ncmd show = app.f"
            ),
            "C005",
            "Secret cannot be encoded or output",
        );
    }
    rejected(
        "f(value: Secret) (out: Text) { out = value }",
        "C005",
        "expected Text",
    );
    rejected(
        "f(value: Secret) (out: Int) { out = length(value) }",
        "C005",
        "builtin does not accept",
    );
    rejected(
        "const key: Secret = \"not-a-secret-constructor\"",
        "C005",
        "expected Secret",
    );
    check("setting key: Secret\nf(value: Secret?) (out: Bool) { out = value != null }").unwrap();
}
