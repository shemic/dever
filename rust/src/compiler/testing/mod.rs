//! 每个 Test 文件独立检查、构建和执行；生产合同先核对，fake 不改变项目源码。
mod runner;
mod settings;
use crate::compiler::{
    build,
    check::{ownership, program},
    emit,
    model::*,
    project::{Module, Project, Role},
};
use crate::syntax::{ast, names};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub fn run(
    production: &Project,
    checked: &Program,
    filter: Option<&str>,
    timeout: Duration,
    profile: build::Profile,
) -> Result<bool> {
    production.check_api(checked)?;
    let cases = discover(&production.root.join("test"))?;
    let selected = cases
        .into_iter()
        .filter(|(_, name)| filter.is_none_or(|f| name == f || name.starts_with(&format!("{f}."))))
        .collect::<Vec<_>>();
    if selected.is_empty() {
        return Err("test selection matches no cases".into());
    }
    let mut success = true;
    for (path, name) in selected {
        let result =
            prepare(&production.root, &path, &name).and_then(|(project, program, entry)| {
                let decisions = ownership::analyze(&program);
                let mut files = emit::emit(&program, &decisions, &project.sources);
                files
                    .get_mut("main.rs")
                    .unwrap()
                    .text
                    .push_str(&emit::application::test_entry(
                        &program, &decisions, &entry,
                    )?);
                let artifact = build::compile(&path, &program, &files, profile, &project, None)?;
                runner::execute(artifact, &program, &project, timeout)
            });
        match result {
            Ok(()) => println!("PASS {name}"),
            Err(error) => {
                success = false;
                eprintln!("FAIL {name}\n{error}");
            }
        }
    }
    Ok(success)
}

fn discover(root: &Path) -> Result<Vec<(PathBuf, String)>> {
    match fs::symlink_metadata(root) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
        Ok(metadata) if !metadata.is_dir() || metadata.is_symlink() => {
            return Err("test must be a regular directory".into());
        }
        Ok(_) => {}
    }

    let mut found = Vec::new();
    let mut pending = vec![root.to_owned()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory)? {
            let entry = entry?;
            let path = entry.path();
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                return Err(format!("{}: test source cannot be a symlink", path.display()).into());
            }
            if kind.is_dir() {
                pending.push(path);
                continue;
            }
            if !crate::compiler::project::is_source(&path) {
                continue;
            }
            let relative = path.strip_prefix(root)?.with_extension("");
            let parts = relative
                .iter()
                .map(|part| part.to_str().ok_or("test path must be UTF-8"))
                .collect::<std::result::Result<Vec<_>, _>>()?;
            if !kind.is_file() || parts.len() != 3 || !parts.iter().all(|part| names::snake(part)) {
                return Err(format!(
                    "{}: expected test/component/domain/topic.dever",
                    path.display()
                )
                .into());
            }
            let name = parts.join(".");
            found.push((path, name));
        }
    }
    found.sort_by(|a, b| a.1.cmp(&b.1));
    Ok(found)
}

fn diagnostics(project: &Project) -> Result<()> {
    if let Some(error) = project.diagnostics.first() {
        return Err(error.render(&project.sources[error.span.source]).into());
    }
    Ok(())
}
fn load_case(root: &Path, path: &Path, name: &str) -> Result<(Project, String)> {
    let mut project = Project::load(root)?;
    let parts = name.split('.').collect::<Vec<_>>();
    project.add_test(
        path,
        Module {
            standalone: false,
            component: parts[0].into(),
            domain: parts[1].into(),
            role: Role::Test,
            topic: Some(parts[2].into()),
        },
    )?;
    diagnostics(&project)?;
    let source = project
        .modules
        .iter()
        .position(|m| m.role == Role::Test)
        .unwrap();
    let entry_name = parts[2]
        .split('_')
        .enumerate()
        .map(|(i, word)| {
            if i == 0 {
                word.into()
            } else {
                format!("{}{}", word[..1].to_ascii_uppercase(), &word[1..])
            }
        })
        .collect::<String>();
    let entry = project.modules[source].qualify(&entry_name);
    let functions = project
        .declarations
        .iter()
        .filter_map(|d| {
            if let ast::Declaration::Function(f) = d {
                Some(f)
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    if !functions.iter().any(|f| {
        f.span.source == source
            && f.name == entry_name
            && f.inputs.is_empty()
            && f.outputs.is_empty()
            && !f.transaction
    }) {
        return Err(format!("{name}: expected {entry_name}() () Test entry").into());
    }
    let fake = functions
        .iter()
        .any(|f| f.span.source == source && f.name.starts_with("port."));
    if fake {
        let test = &project.modules[source];
        project.declarations.retain(|d| {
            let module = &project.modules[d.span().source];
            !(module.role == Role::Adapter && module.same_domain(test))
        });
    }
    Ok((project, entry))
}
fn prepare(root: &Path, path: &Path, name: &str) -> Result<(Project, Program, String)> {
    let (mut project, entry) = load_case(root, path, name)?;
    format_case(&mut project, path, true)?;
    let mut program = program::check(&project.declarations, &project.modules)
        .map_err(|e| e.render(&project.sources[e.span.source]))?;
    let target = program
        .functions
        .iter()
        .position(|f| f.signature.name == entry)
        .unwrap();
    let mut pending = vec![target];
    let mut seen = std::collections::BTreeSet::new();
    let job_targets = program
        .jobs
        .iter()
        .map(|job| {
            program
                .functions
                .iter()
                .position(|f| f.signature.name == job.target)
                .unwrap()
        })
        .collect::<Vec<_>>();
    let mut traced = std::collections::BTreeSet::new();
    while let Some(index) = pending.pop() {
        if !seen.insert(index) {
            continue;
        }
        let function = &program.functions[index];
        if project.modules[function.signature.span.source].role == Role::Adapter {
            return Err(
                format!("{name}: a reachable Port requires a complete case-local fake").into(),
            );
        }
        pending.extend(
            program
                .calls
                .iter()
                .filter(|call| call.caller == index)
                .map(|call| call.target),
        );

        let expressions: Vec<_> = match &function.body {
            Body::Statements { statements, .. } => {
                statements.iter().map(Statement::value).collect()
            }
            Body::Rule(rows) => rows.iter().flat_map(|r| &r.results).collect(),
            Body::Loop(value) => value.expressions().collect(),
            Body::Contract => Vec::new(),
            Body::Dispatch(dispatch) => dispatch.variants.iter().map(|v| &v.call).collect(),
        };
        for expression in expressions {
            expression.visit(&mut |value| {
                if matches!(
                    value.kind,
                    ExpressionKind::Builtin(Builtin::Test(TestOp::DrainJobs(true)), _)
                ) {
                    // 排空直接调用生产 Job；其 Port 同样经过可达 fake 检查。
                    pending.extend(&job_targets);
                }
                if let ExpressionKind::Builtin(Builtin::Test(TestOp::AssertRow(_)), values) =
                    &value.kind
                {
                    let ExpressionKind::Call(target, _) = values[0].kind else {
                        unreachable!()
                    };
                    traced.insert(target);
                }
                true
            });
        }
    }
    for target in traced {
        program.functions[target].test_trace = true;
    }
    program.testing = true;
    program.commands.clear();
    program.http.clear();
    Ok((project, program, entry))
}

pub fn format(root: &Path, check: bool) -> Result<()> {
    if root.is_file() {
        return Ok(());
    }
    for (path, name) in discover(&root.join("test"))? {
        let (mut project, _) = load_case(root, &path, &name)?;
        format_case(&mut project, &path, check)?;
    }
    Ok(())
}

fn format_case(project: &mut Project, path: &Path, check: bool) -> Result<()> {
    crate::compiler::format::fill_kinds(project)
        .map_err(|e| e.render(&project.sources[e.span.source]))?;
    let source = project
        .modules
        .iter()
        .position(|m| m.role == Role::Test)
        .unwrap();
    let text = crate::compiler::format::source(
        &project.sources[source],
        project
            .declarations
            .iter()
            .filter(|d| d.span().source == source),
    );
    if text != project.sources[source].text {
        if check {
            return Err(
                format!("{}: source is not formatted; run dever fmt", path.display()).into(),
            );
        }
        fs::write(path, text.as_bytes())?;
    }
    Ok(())
}
