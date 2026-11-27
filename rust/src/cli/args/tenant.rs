//! 管理命令复用生成程序的身份和数据库边界，CLI 不另开数据库。
use super::Args;
use dever::compiler::build::Profile;

pub(super) fn parse(mut values: impl Iterator<Item = String>) -> Result<Args, String> {
    let operation = values.next().ok_or("missing tenant operation")?;
    let enabled = if operation == "component" {
        Some(match values.next().as_deref() {
            Some("enable") => true,
            Some("disable") => false,
            _ => return Err("expected component enable or disable".into()),
        })
    } else {
        None
    };
    let source = values.next().ok_or("missing project root")?.into();
    let tenant = positive_id(values.next(), "tenant")?;
    let (command, input) = match operation.as_str() {
        "migrate" => (
            "dever.tenant.migrate",
            serde_json::json!({"tenant": tenant}),
        ),
        "owner" => {
            let site = values.next().ok_or("missing owner site")?;
            let user = positive_id(values.next(), "user")?;
            (
                "dever.auth.owner",
                serde_json::json!({"tenant": tenant, "site": site, "user_id": user}),
            )
        }
        "component" => {
            let component = values.next().ok_or("missing component name")?;
            (
                "dever.tenant.component",
                serde_json::json!({"tenant": tenant, "component": component, "enabled": enabled.unwrap()}),
            )
        }
        _ => return Err("expected tenant migrate, owner or component".into()),
    };
    if values.next().is_some() {
        return Err("unexpected tenant command argument".into());
    }
    Ok(Args {
        filter: None,
        target: None,
        timeout_ms: 60000,
        command: "run".into(),
        source,
        output: None,
        entry: "main".into(),
        profile: Profile::Dev,
        check: false,
        forwarded: vec![command.into(), input.to_string()],
        json: false,
        links: false,
        symbol: None,
        depth: 1,
    })
}

fn positive_id(value: Option<String>, name: &str) -> Result<i64, String> {
    value
        .and_then(|value| value.parse().ok())
        .filter(|value| *value > 0)
        .ok_or_else(|| format!("{name} requires a positive internal id"))
}
