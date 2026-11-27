//! Query 由成熟 form 解码器转换标量；JSON 复用生成字段的唯一校验位置。
use super::Error;
use crate::http::IncomingRequest;
use hyper::header::CONTENT_TYPE;
use serde::de::DeserializeOwned;

pub fn query<T: DeserializeOwned>(request: &IncomingRequest) -> Result<T, Error> {
    if !request.body.is_empty() {
        return Err(Error::invalid("query entry does not accept a body"));
    }
    let query = request.head.target.query().unwrap_or("");
    serde_urlencoded::from_str(query).map_err(|_| Error::invalid("invalid query fields"))
}
pub fn json<T: DeserializeOwned>(
    request: &IncomingRequest,
    shallow: bool,
    dynamic: bool,
    sensitive: bool,
) -> Result<T, Error> {
    if request.head.target.query().is_some() {
        return Err(Error::invalid("JSON entry does not accept query fields"));
    }
    let mut types = request.head.headers.get_all(CONTENT_TYPE).iter();
    let mime = types
        .next()
        .ok_or_else(|| Error::invalid("missing JSON content type"))?;
    let mime =
        std::str::from_utf8(mime.as_bytes()).map_err(|_| Error::invalid("invalid content type"))?;
    if types.next().is_some()
        || !mime
            .split(';')
            .next()
            .unwrap()
            .trim()
            .eq_ignore_ascii_case("application/json")
    {
        return Err(Error::invalid("expected JSON content type"));
    }
    let input =
        std::str::from_utf8(&request.body).map_err(|_| Error::invalid("JSON must be UTF-8"))?;
    if dynamic {
        crate::wire::decode_dynamic(input, sensitive)
    } else {
        crate::wire::decode(input, shallow, sensitive)
    }
    .map_err(Error::invalid)
}
