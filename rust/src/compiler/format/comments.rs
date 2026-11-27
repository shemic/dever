//! 把注释放回 AST 格式化后的源码。只对有注释的文件对齐词法项。

use crate::syntax::{
    lex::{self, token::Kind},
    source::{Source, Span},
};
use similar::{DiffTag, capture_diff_slices};

// 单独一行的注释不改变代码排版；分段比较避免重新扫描整份源码。
pub(super) fn standalone_lines(source: &Source, mut formatted: &str) -> bool {
    let mut start = 0;
    for span in &source.comments {
        let prefix = &source.text[start..span.start];
        let line_start = prefix.rfind('\n').map_or(0, |line| line + 1);
        let (code, indentation) = prefix.split_at(line_start);
        if !indentation.trim_matches([' ', '\t']).is_empty()
            || !source.text[span.end..].starts_with('\n')
        {
            return false;
        }
        let Some(rest) = formatted.strip_prefix(code) else {
            return false;
        };
        formatted = rest;
        start = span.end + 1;
    }
    formatted == &source.text[start..]
}

pub(super) fn restore(source: &Source, formatted: String) -> String {
    let formatted = Source::new(source.id, &source.path, formatted);
    let (original_spans, original_words) = code(source);
    let (formatted_spans, formatted_words) = code(&formatted);
    // 格式化可以去掉括号、改写数字、填 kind；注释用仍然对应的词法项定位。
    let mut matches =
        capture_diff_slices(similar::Algorithm::Myers, &original_words, &formatted_words)
            .into_iter()
            .filter(|op| op.tag() == DiffTag::Equal)
            .flat_map(|op| op.old_range().zip(op.new_range()))
            .peekable();

    let text = &formatted.text;
    let mut inserts = Vec::with_capacity(source.comments.len());
    let mut left = None;
    for comment in &source.comments {
        while matches
            .peek()
            .is_some_and(|&(index, _)| original_spans[index].end <= comment.start)
        {
            left = matches.next();
        }
        let right = matches.peek().copied();
        let value = &source.text[comment.start..comment.end];
        let line_comment = value.starts_with('#');
        let same_line_left = left.filter(|&(index, _)| {
            !source.text[original_spans[index].end..comment.start].contains(['\r', '\n'])
        });
        if let Some((_, index)) = same_line_left {
            let end = formatted_spans[index].end;
            let tail = text[end..].trim_start_matches([' ', '\t']);
            if !line_comment || tail.is_empty() || tail.starts_with('\n') {
                let space = if !line_comment
                    && text
                        .as_bytes()
                        .get(end)
                        .is_some_and(|byte| !byte.is_ascii_whitespace())
                {
                    " "
                } else {
                    ""
                };
                inserts.push((end, format!(" {value}{space}")));
                continue;
            }
        }

        let next = right.map_or(text.len(), |(_, index)| formatted_spans[index].start);
        if !line_comment
            && right.is_some_and(|(index, _)| {
                !source.text[comment.end..original_spans[index].start].contains(['\r', '\n'])
            })
        {
            inserts.push((next, format!("{value} ")));
        } else {
            // 折成一行的表达式里不能插入 #；把说明放到这条代码上方。
            let start = text[..next].rfind('\n').map_or(0, |newline| newline + 1);
            let line = &text[start..next];
            let indent = &line[..line.len() - line.trim_start_matches(' ').len()];
            inserts.push((start, format!("{indent}{value}\n")));
        }
    }
    inserts.sort_by_key(|&(offset, _)| offset);
    let mut result = String::with_capacity(text.len().max(source.text.len()));
    let mut end = 0;
    for (offset, comment) in inserts {
        result.push_str(&text[end..offset]);
        result.push_str(&comment);
        end = offset;
    }
    result.push_str(&text[end..]);
    result
}

fn code(source: &Source) -> (Vec<Span>, Vec<&str>) {
    lex::scan_with_diagnostics(source, 0..source.text.len())
        .0
        .into_iter()
        .filter(|token| !matches!(token.kind, Kind::Newline | Kind::End))
        .map(|token| (token.span, &source.text[token.span.start..token.span.end]))
        .unzip()
}
