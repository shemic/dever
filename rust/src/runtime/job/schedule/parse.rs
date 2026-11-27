//! 编译器与运行库共用五字段 UTC 合同；日期算法直接使用 croner。
pub(super) fn parse(cron: &str) -> Result<croner::Cron, String> {
    let fields = cron.split_ascii_whitespace().collect::<Vec<_>>();
    if fields.len() != 5
        || !cron
            .bytes()
            .all(|b| b.is_ascii_digit() || b.is_ascii_whitespace() || b"*,-/".contains(&b))
        || fields[4].split(',').any(|part| {
            part.split('/')
                .next()
                .unwrap()
                .split('-')
                .any(|number| number != "*" && number.parse::<u32>().is_ok_and(|n| n > 6))
        })
    {
        return Err("cron requires five numeric UTC fields; weekdays are 0..6".into());
    }
    croner::parser::CronParser::builder()
        .seconds(croner::parser::Seconds::Disallowed)
        .year(croner::parser::Year::Disallowed)
        .build()
        .parse(cron)
        .map_err(|cause| format!("invalid Job cron: {cause}"))
}
