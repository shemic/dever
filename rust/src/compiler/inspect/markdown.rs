//! 使用 CommonMark 事件定位标题，代码围栏内的示例不会成为文档绑定。

use pulldown_cmark::{Event, HeadingLevel, Parser, Tag, TagEnd};

pub(super) fn sections(text: &str) -> Vec<(String, usize, String)> {
    let mut headings = Vec::new();
    let mut heading = None;
    let mut depth = 0;
    for (event, range) in Parser::new(text).into_offset_iter() {
        let opening = matches!(event, Event::Start(_));
        let closing = matches!(event, Event::End(_));
        match event {
            Event::Start(Tag::Heading {
                level: HeadingLevel::H2,
                ..
            }) if depth == 0 => {
                heading = Some((String::new(), range.start));
            }
            Event::Text(value) | Event::Code(value) => {
                if let Some((name, _)) = &mut heading {
                    name.push_str(&value);
                }
            }
            Event::End(TagEnd::Heading(HeadingLevel::H2)) if heading.is_some() => {
                let (name, start) = heading.take().unwrap();
                headings.push((name, start, range.end));
            }
            _ => {}
        }
        if opening {
            depth += 1;
        } else if closing {
            depth -= 1;
        }
    }
    let mut previous = 0;
    let mut line = 0;
    headings
        .iter()
        .enumerate()
        .map(|(position, (name, start, body))| {
            let end = headings.get(position + 1).map_or(text.len(), |next| next.1);
            line += text[previous..*start]
                .bytes()
                .filter(|byte| *byte == b'\n')
                .count();
            previous = *start;
            (
                name.trim().to_owned(),
                line,
                text[*body..end].trim().to_owned(),
            )
        })
        .collect()
}
