//! 在真实入口完成字段/文件限额和类型边界，内部不再重复校验。
use super::*;
use crate::{Bytes, api::Error, http::IncomingRequest};
use futures_util::TryStreamExt;
use hyper::header::CONTENT_TYPE;
use std::io::Write;

pub async fn read(
    request: &IncomingRequest,
    body: crate::http::Body,
    config: &Config,
    tenant: Option<i64>,
    file_name: &str,
    fields: &[&str],
    scope: &Scope,
) -> Result<Multipart, Error> {
    if request.head.target.query().is_some() {
        return Err(Error::invalid("multipart does not accept query fields"));
    }
    let mut types = request.head.headers.get_all(CONTENT_TYPE).iter();
    let content = types
        .next()
        .ok_or_else(|| Error::invalid("missing multipart content type"))?;
    if types.next().is_some() {
        return Err(Error::invalid("duplicate multipart content type"));
    }
    let boundary = multer::parse_boundary(
        std::str::from_utf8(content.as_bytes())
            .map_err(|_| Error::invalid("invalid multipart content type"))?,
    )
    .map_err(protocol)?;
    let limits = &config.limits;
    let allowed = std::iter::once(file_name)
        .chain(fields.iter().copied())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    let constraints = multer::Constraints::new()
        .allowed_fields(allowed)
        .size_limit(
            multer::SizeLimit::new()
                .per_field(limits.field_bytes)
                .for_field(file_name, limits.file_bytes),
        );
    let stream = body.stream(limits.total_bytes as usize);
    futures_util::pin_mut!(stream);
    let mut multipart = multer::Multipart::with_constraints(&mut stream, boundary, constraints);
    let mut output = Vec::new();
    let mut upload = None;
    let mut count = 0;
    while let Some(mut field) = multipart.next_field().await.map_err(protocol)? {
        count += 1;
        if count > limits.parts {
            return Err(Error::new(413, "too many multipart parts"));
        }
        let name = field
            .name()
            .ok_or_else(|| Error::invalid("multipart field has no name"))?
            .to_owned();
        if output.iter().any(|(key, _)| key == &name) || (name == file_name && upload.is_some()) {
            return Err(Error::invalid("duplicate multipart field"));
        }
        if field
            .headers()
            .iter()
            .map(|(k, v)| k.as_str().len() + v.as_bytes().len() + 4)
            .sum::<usize>()
            > limits.header_bytes
        {
            return Err(Error::new(413, "multipart headers exceed configured limit"));
        }
        if name == file_name {
            let filename = field
                .file_name()
                .ok_or_else(|| Error::invalid("upload requires a filename"))?
                .to_owned();
            if filename.len() > limits.filename_bytes {
                return Err(Error::new(413, "filename exceeds configured limit"));
            }
            let content_type = field
                .content_type()
                .map_or_else(String::new, ToString::to_string);
            let directory = config.destination(tenant);
            let mut value = scope
                .parallel(move || {
                    std::fs::create_dir_all(&directory)?;
                    let file = tempfile::Builder::new()
                        .prefix(".upload-")
                        .tempfile_in(&directory)?;
                    Ok::<_, io::Error>(Upload {
                        file,
                        directory,
                        filename,
                        content_type,
                        size: 0,
                    })
                })
                .await
                .map_err(worker)?
                .map_err(disk)?;
            while let Some(chunk) = field.chunk().await.map_err(protocol)? {
                value = write(value, chunk, scope).await?;
            }
            upload = Some(value);
        } else {
            if field.file_name().is_some() {
                return Err(Error::invalid("scalar field cannot contain a file"));
            }
            if output.len() == limits.fields {
                return Err(Error::new(413, "too many multipart fields"));
            }
            let bytes = field.bytes().await.map_err(protocol)?;
            let value = String::from_utf8(bytes.to_vec())
                .map_err(|_| Error::invalid("multipart scalar must be UTF-8"))?;
            output.push((name, value));
        }
    }
    drop(multipart);
    // multipart 终止边界之后仍须读取协议结束，不能漏掉正文预算或非法 trailers。
    while stream
        .try_next()
        .await
        .map_err(|e| protocol(multer::Error::StreamReadFailed(Box::new(e))))?
        .is_some()
    {}
    Ok(Multipart {
        upload: upload.ok_or_else(|| Error::invalid("missing upload"))?,
        fields: output,
    })
}

async fn write(mut upload: Upload, chunk: Bytes, scope: &Scope) -> Result<Upload, Error> {
    scope
        .parallel(move || {
            upload.file.write_all(&chunk)?;
            upload.size += chunk.len() as i64;
            Ok::<_, io::Error>(upload)
        })
        .await
        .map_err(worker)?
        .map_err(disk)
}
fn worker(error: crate::task::Error) -> Error {
    Error::new(503, format!("upload worker: {error:?}"))
}
fn disk(error: io::Error) -> Error {
    Error::new(500, error.to_string())
}
fn protocol(error: multer::Error) -> Error {
    let mut limit = false;
    let mut cause = std::error::Error::source(&error);
    while let Some(current) = cause {
        limit |= current.is::<http_body_util::LengthLimitError>()
            || current
                .downcast_ref::<io::Error>()
                .and_then(io::Error::get_ref)
                .is_some_and(|e| e.is::<http_body_util::LengthLimitError>());
        cause = current.source();
    }
    let status = if limit
        || matches!(
            error,
            multer::Error::FieldSizeExceeded { .. } | multer::Error::StreamSizeExceeded { .. }
        ) {
        413
    } else {
        400
    };
    Error::new(status, error.to_string())
}
