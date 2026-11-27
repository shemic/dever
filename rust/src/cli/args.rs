//! 参数形状在 CLI 校验；不把无效选项解释成另一种命令。

use dever::compiler::build::{self, Profile, Target};
use std::path::PathBuf;
mod package;
mod tenant;

pub struct Args {
    pub filter: Option<String>,
    pub timeout_ms: u64,
    pub command: String,
    pub source: PathBuf,
    pub output: Option<PathBuf>,
    pub entry: String,
    pub profile: Profile,
    pub target: Option<Target>,
    pub check: bool,
    pub forwarded: Vec<String>,
    pub json: bool,
    pub links: bool,
    pub symbol: Option<String>,
    pub depth: usize,
}

pub fn parse(mut values: impl Iterator<Item = String>) -> Result<Option<Args>, String> {
    let command = values.next().unwrap_or_else(|| "help".into());
    if matches!(command.as_str(), "help" | "--help" | "-h") {
        println!(
            "dever --licenses\ndever new <new-directory>\ndever fmt <source> [--check]\ndever check <source>\ndever test <project> [--filter component.domain.topic] [--timeout-ms 60000] [--profile dev|release]\ndever api <source> [--json] [--output <new-file>]\ndever client <source> [--output <new-file>]\ndever inspect <source> [--json] [--symbol name --depth n]\ndever inspect <source> --links [--check]\ndever build <source> --output <new-file> [--entry name] [--profile dev|release] [--target linux-x86_64|linux-aarch64]\ndever run <source> [--entry name] [--profile dev|release] [-- [--tenant id] command json]\ndever package add|update|remove|list|doctor <project> [spec...]\ndever package export <project> <package> <resource-directory> --output <new-directory>\ndever lib install <project>\ndever tenant migrate <project> <tenant-id>\ndever tenant owner <project> <tenant-id> <site> <user-id>\ndever tenant component enable|disable <project> <tenant-id> <component>"
        );
        return Ok(None);
    }
    if command == "--version" {
        println!("dever {}", env!("CARGO_PKG_VERSION"));
        return Ok(None);
    }
    if command == "--licenses" {
        build::write_licenses(&mut std::io::stdout().lock()).map_err(|error| error.to_string())?;
        return Ok(None);
    }
    if matches!(command.as_str(), "package" | "lib") {
        return package::parse(&command, values).map(Some);
    }
    if command == "tenant" {
        return tenant::parse(values).map(Some);
    }
    if !matches!(
        command.as_str(),
        "new" | "fmt" | "check" | "build" | "run" | "inspect" | "api" | "test" | "client"
    ) {
        return Err(format!("unknown command {command}"));
    }
    let source = values.next().ok_or("missing source path")?.into();
    let mut args = Args {
        filter: None,
        target: None,
        timeout_ms: 60000,
        profile: if command == "build" {
            Profile::Release
        } else {
            Profile::Dev
        },
        command,
        source,
        output: None,
        entry: "main".into(),
        check: false,
        forwarded: Vec::new(),
        json: false,
        links: false,
        symbol: None,
        depth: 1,
    };
    let mut seen = std::collections::HashSet::new();
    while let Some(option) = values.next() {
        if !seen.insert(option.clone()) {
            return Err(format!("repeated argument {option}"));
        }
        match option.as_str() {
            "--target" if args.command == "build" => {
                args.target = Some(Target::parse(
                    &values.next().ok_or("missing build target")?,
                )?);
            }
            "--filter" if args.command == "test" => {
                args.filter = Some(values.next().ok_or("missing test filter")?)
            }
            "--timeout-ms" if args.command == "test" => {
                args.timeout_ms = values
                    .next()
                    .ok_or("missing test timeout")?
                    .parse()
                    .map_err(|_| "test timeout must be a positive integer")?;
                if args.timeout_ms == 0 {
                    return Err("test timeout must be positive".into());
                }
            }
            "--json" if matches!(args.command.as_str(), "inspect" | "api") => args.json = true,
            "--links" if args.command == "inspect" => args.links = true,
            "--symbol" if args.command == "inspect" => {
                args.symbol = Some(values.next().ok_or("missing symbol name")?)
            }
            "--depth" if args.command == "inspect" => {
                args.depth = values
                    .next()
                    .ok_or("missing depth")?
                    .parse()
                    .map_err(|_| "depth must be a non-negative integer")?
            }
            "--check" if matches!(args.command.as_str(), "fmt" | "inspect") => args.check = true,
            "--output" if matches!(args.command.as_str(), "build" | "api" | "client") => {
                args.output = Some(values.next().ok_or("missing output path")?.into())
            }
            "--entry" if matches!(args.command.as_str(), "build" | "run" | "test") => {
                args.entry = values.next().ok_or("missing entry name")?
            }
            "--profile" if matches!(args.command.as_str(), "build" | "run" | "test") => {
                args.profile = match values.next().as_deref() {
                    Some("dev") => Profile::Dev,
                    Some("release") => Profile::Release,
                    _ => return Err("profile must be dev or release".into()),
                }
            }
            "--" if args.command == "run" => {
                args.forwarded.extend(values);
                break;
            }
            _ => return Err(format!("invalid argument {option}")),
        }
    }
    if args.command == "build" && args.output.is_none() {
        return Err("build requires --output".into());
    }
    if args.command == "inspect" {
        if args.check && !args.links {
            return Err("inspect --check requires --links".into());
        }
        if args.links && (args.json || args.symbol.is_some() || seen.contains("--depth")) {
            return Err("--links cannot be combined with --json, --symbol or --depth".into());
        }
    }
    Ok(Some(args))
}
