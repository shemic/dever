//! 内容未变不写；生成文件共用同目录原子替换，失败保留原原因。

use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::Path,
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub(crate) fn write(path: &Path, content: &[u8]) -> Result<bool> {
    match fs::read(path) {
        Ok(old) if old == content => return Ok(false),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    fs::create_dir_all(path.parent().unwrap())?;
    let temporary = path.with_extension(format!("next-{}", std::process::id()));
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    let result = output
        .write_all(content)
        .and_then(|()| output.sync_all())
        .and_then(|()| fs::rename(&temporary, path));
    if let Err(error) = result {
        fs::remove_file(&temporary)
            .map_err(|cleanup| format!("{error}; removing temporary output: {cleanup}"))?;
        return Err(error.into());
    }
    Ok(true)
}
