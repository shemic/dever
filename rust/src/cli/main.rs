//! 命令只组织共同编译管线；格式化、检查和索引不启动原生构建。

mod args;
use dever::compiler::{build, check::program, format, project::Project};
use std::{fs, process::ExitCode};

fn main() -> ExitCode {
    match execute() {
        Ok(code) => code,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn execute() -> Result<ExitCode, Box<dyn std::error::Error>> {
    let Some(args) = args::parse(std::env::args().skip(1))? else {
        return Ok(ExitCode::SUCCESS);
    };
    if args.command == "new" {
        dever::compiler::project::create(&args.source)?;
        return Ok(ExitCode::SUCCESS);
    }
    if let Some(operation) = args.command.strip_prefix("package:") {
        println!(
            "{}",
            dever::compiler::package::execute(
                operation,
                &args.source,
                &args.forwarded,
                args.output.as_deref()
            )?
        );
        return Ok(ExitCode::SUCCESS);
    }
    if args.command == "lib:install" {
        if !args.forwarded.is_empty() {
            return Err("lib install does not accept specs".into());
        }
        dever::compiler::package::install(&args.source)?;
        println!("{}", dever::compiler::external::install(&args.source)?);
        return Ok(ExitCode::SUCCESS);
    }
    let mut project = Project::load(&args.source)?;
    if args.command == "inspect" {
        let index = dever::compiler::inspect::analyze(
            &project,
            args.symbol.as_deref(),
            args.depth,
            args.links,
        )?;
        if args.links {
            index.write_links(&project, args.check)?;
        } else if args.json {
            use std::io::Write;
            // 索引直接写入标准缓冲，不再为整份 JSON 分配第二份文本。
            let mut output = std::io::BufWriter::new(std::io::stdout().lock());
            serde_json::to_writer(&mut output, &index)?;
            writeln!(output)?;
            output.flush()?;
        } else {
            print!("{}", index.text());
        }
        return Ok(ExitCode::SUCCESS);
    }
    if !project.diagnostics.is_empty() {
        return Err(project
            .diagnostics
            .iter()
            .map(|error| error.render(&project.sources[error.span.source]))
            .collect::<Vec<_>>()
            .join("\n")
            .into());
    }
    {
        format::fill_kinds(&mut project)
            .map_err(|error| error.render(&project.sources[error.span.source]))?;
        let mut groups = vec![Vec::new(); project.sources.len()];
        for declaration in &project.declarations {
            groups[declaration.span().source].push(declaration);
        }
        for (source, declarations) in project.sources.iter().zip(groups) {
            if project.modules[source.id].bundled_library()
                || !source.path.starts_with(&project.root)
            {
                continue;
            }
            let formatted = format::source(source, declarations);
            if formatted != source.text {
                if args.command == "fmt" && !args.check {
                    fs::write(&source.path, formatted.as_bytes())?;
                } else {
                    return Err(format!(
                        "{}: source is not formatted; run dever fmt",
                        source.path.display()
                    )
                    .into());
                }
            }
        }
    }
    if args.command == "fmt" {
        dever::compiler::testing::format(&project.root, args.check)?;
        return Ok(ExitCode::SUCCESS);
    }
    let program = program::check(&project.declarations, &project.modules).map_err(|error| {
        let mut message = error.render(&project.sources[error.span.source]);
        for (span, reason) in &error.related {
            let source = &project.sources[span.source];
            let (line, column) = source.position(span.start);
            message.push_str(&format!(
                "\n{}:{line}:{column}: {reason}",
                source.path.display()
            ));
        }
        message
    })?;
    if matches!(args.command.as_str(), "api" | "client") {
        let snapshot = if args.command == "client" {
            project.check_api(&program)?;
            dever::compiler::client::typescript(&program)
        } else if args.json {
            serde_json::to_string(&project.data_metadata(&program))? + "\n"
        } else {
            project.api_snapshot(&program)
        };
        if let Some(path) = args.output {
            use std::io::Write;
            let mut output = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)?;
            output.write_all(snapshot.as_bytes())?;
            output.sync_all()?;
        } else {
            print!("{snapshot}");
        }
        return Ok(ExitCode::SUCCESS);
    }
    if args.command == "test" {
        let passed = dever::compiler::testing::run(
            &project,
            &program,
            args.filter.as_deref(),
            std::time::Duration::from_millis(args.timeout_ms),
            args.profile,
        )?;
        return Ok(if passed {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        });
    }
    if args.command == "check" {
        project.check_tenant_access(&program)?;
        project.check_api(&program)?;
        return Ok(ExitCode::SUCCESS);
    }
    if args.command == "build" {
        let artifact = build::build(&project, &program, &args.entry, args.profile, args.target)?;
        artifact.publish(args.output.as_ref().unwrap())?;
    } else {
        let status = build::run(
            &project,
            &program,
            &args.entry,
            args.profile,
            args.forwarded,
        )?;
        return Ok(if status.success() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        });
    }
    Ok(ExitCode::SUCCESS)
}
