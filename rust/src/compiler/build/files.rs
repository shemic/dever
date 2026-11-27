//! 仅替换编译器记录的生成文件，原子写入且不碰未登记文件。

use super::*;
use crate::compiler::files::write;
use serde_json::json;

pub(super) fn stage(
    directory: &Path,
    generated: &BTreeMap<String, emit::Generated>,
    sources: &[crate::syntax::source::Source],
    resources: &str,
) -> Result<()> {
    let manifest = directory.join("generated-files.json");
    let previous: Vec<String> = match fs::read(&manifest) {
        Ok(bytes) => serde_json::from_slice(&bytes)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error.into()),
    };
    for path in &previous {
        if !Path::new(path)
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
            || !path.ends_with(".rs")
        {
            return Err("invalid generated-file manifest path".into());
        }
    }
    for (path, source) in generated {
        write(
            &directory.join(path),
            if path == "external.rs" {
                resources.as_bytes()
            } else {
                source.text.as_bytes()
            },
        )?;
    }
    for path in previous {
        if !generated.contains_key(&path) {
            match fs::remove_file(directory.join(&path)) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        }
    }
    write(
        &manifest,
        &serde_json::to_vec(&generated.keys().collect::<Vec<_>>())?,
    )?;
    let mappings = generated.iter().map(|(file, output)| (file, output.mappings.iter().map(|mapping| json!({"start":mapping.start,"end":mapping.end,"source":mapping.source.source,"source_start":mapping.source.start,"source_end":mapping.source.end})).collect::<Vec<_>>())).collect::<BTreeMap<_, _>>();
    write(
        &directory.join("source-map.json"),
        &serde_json::to_vec(
            &json!({"files":sources.iter().map(|source| &source.path).collect::<Vec<_>>(),"mappings":mappings}),
        )?,
    )?;
    Ok(())
}

pub(super) fn diagnostic(
    message: &serde_json::Value,
    generated: &BTreeMap<String, emit::Generated>,
    sources: &[crate::syntax::source::Source],
    diagnostics: &mut String,
) {
    if message["level"] != "error" {
        return;
    }
    if let Some(rendered) = message["rendered"].as_str() {
        diagnostics.push_str(rendered);
    }
    for span in message["spans"].as_array().expect("rustc diagnostic spans") {
        if span["is_primary"] != true {
            continue;
        }
        let Some(file) = span["file_name"]
            .as_str()
            .and_then(|name| generated.get(name))
        else {
            continue;
        };
        let start = span["byte_start"].as_u64().unwrap() as usize;
        let end = span["byte_end"].as_u64().unwrap() as usize;
        if let Some(mapping) = file
            .mappings
            .iter()
            .filter(|mapping| mapping.start <= start && end <= mapping.end)
            .min_by_key(|mapping| mapping.end - mapping.start)
        {
            let source = &sources[mapping.source.source];
            let (line, column) = source.position(mapping.source.start);
            diagnostics.push_str(&format!(
                "\nDever: {}:{line}:{column}\n",
                source.path.display()
            ));
        }
    }
}
