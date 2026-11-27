use super::*;
pub(super) fn parse(
    command: &str,
    mut values: impl Iterator<Item = String>,
) -> Result<Args, String> {
    let operation = values.next().ok_or("missing Package operation")?;
    if command == "lib" && operation != "install"
        || command == "package"
            && !matches!(
                operation.as_str(),
                "add" | "update" | "remove" | "list" | "doctor" | "export"
            )
    {
        return Err("unknown Package operation".into());
    }
    let source = values.next().ok_or("missing project path")?.into();
    let mut output = None;
    let mut specs = Vec::new();
    while let Some(value) = values.next() {
        if value == "--output" && operation == "export" && output.is_none() {
            output = Some(values.next().ok_or("missing output path")?.into());
        } else if value.starts_with('-') {
            return Err(format!("unknown or repeated option {value}"));
        } else {
            specs.push(value);
        }
    }
    Ok(Args {
        filter: None,
        target: None,
        timeout_ms: 60000,
        command: format!("{command}:{operation}"),
        source,
        output,
        entry: "main".into(),
        profile: Profile::Dev,
        check: false,
        forwarded: specs,
        json: false,
        links: false,
        symbol: None,
        depth: 2,
    })
}
