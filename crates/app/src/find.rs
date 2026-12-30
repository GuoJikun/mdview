//! 查找 / 替换的纯文本逻辑（不依赖桌面 UI 状态）。
//!
//! 大小写、全词、正则、选区范围与保留大小写都在这里计算；桌面端只负责查找栏
//! 输入、命中高亮与把算出的替换编辑落到文档事务里。

use std::ops::Range;

use regex::{Regex, RegexBuilder};

/// 构造查找正则。空查询返回 `Err(())`，与桌面端「无效正则」提示保持一致。
pub fn build_regex(
    query: &str,
    case_sensitive: bool,
    whole_word: bool,
    regex_mode: bool,
) -> Result<Regex, ()> {
    if query.is_empty() {
        return Err(());
    }
    let base = if regex_mode {
        query.to_string()
    } else {
        regex::escape(query)
    };
    let pattern = if whole_word {
        format!(r"\b(?:{base})\b")
    } else {
        base
    };
    RegexBuilder::new(&pattern)
        .case_insensitive(!case_sensitive)
        .multi_line(true)
        .build()
        .map_err(|_| ())
}

/// 在整篇文本上查找所有非空匹配；若给出 `scope`，只保留完全落在选区内的命中。
pub fn find_ranges(
    text: &str,
    query: &str,
    case_sensitive: bool,
    whole_word: bool,
    regex_mode: bool,
    scope: Option<&Range<usize>>,
) -> Result<Vec<Range<usize>>, ()> {
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let re = build_regex(query, case_sensitive, whole_word, regex_mode)?;
    let mut ranges: Vec<Range<usize>> = re
        .find_iter(text)
        .map(|m| m.start()..m.end())
        .filter(|r| r.start < r.end)
        .collect();
    if let Some(scope) = scope {
        ranges.retain(|r| r.start >= scope.start && r.end <= scope.end);
    }
    Ok(ranges)
}

/// 展开单个匹配的替换文本：正则模式支持 `$1` / `${name}` 捕获组，普通模式按字面量。
/// 捕获组必须正好覆盖 `range`，否则返回 `None` 让调用方沿用模板。
pub fn expand_replacement(
    regex_mode: bool,
    template: &str,
    src: &str,
    range: &Range<usize>,
    case_sensitive: bool,
    whole_word: bool,
    query: &str,
) -> Option<String> {
    if !regex_mode {
        return Some(template.to_string());
    }
    let re = build_regex(query, case_sensitive, whole_word, regex_mode).ok()?;
    let caps = re.captures_at(src, range.start)?;
    if caps.get(0).map(|m| m.range()) != Some(range.clone()) {
        return None;
    }
    let mut expanded = String::new();
    caps.expand(template, &mut expanded);
    Some(expanded)
}

/// 计算全部替换编辑（按出现顺序、互不重叠、遵守选区范围与保留大小写）。
pub fn replace_all_edits(
    src: &str,
    query: &str,
    case_sensitive: bool,
    whole_word: bool,
    regex_mode: bool,
    scope: Option<&Range<usize>>,
    template: &str,
    preserve: bool,
) -> Result<Vec<(Range<usize>, String)>, ()> {
    let re = build_regex(query, case_sensitive, whole_word, regex_mode)?;
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    let mut last = 0usize;
    for caps in re.captures_iter(src) {
        let Some(m) = caps.get(0) else { continue };
        let range = m.start()..m.end();
        if range.start == range.end || range.start < last {
            continue;
        }
        if let Some(sc) = scope {
            if range.start < sc.start || range.end > sc.end {
                continue;
            }
        }
        let matched = &src[range.clone()];
        let replacement = if regex_mode {
            let mut expanded = String::new();
            caps.expand(template, &mut expanded);
            expanded
        } else {
            template.to_string()
        };
        let final_text = if preserve {
            preserve_case(&replacement, matched)
        } else {
            replacement
        };
        last = range.end;
        edits.push((range, final_text));
    }
    Ok(edits)
}

/// 保留匹配文本的大小写形态：全大写 / 全小写 / 首字母大写其余小写。
pub fn preserve_case(replacement: &str, matched: &str) -> String {
    let has_alpha = matched.chars().any(|c| c.is_alphabetic());
    if !has_alpha {
        return replacement.to_string();
    }
    let letters: Vec<char> = matched.chars().filter(|c| c.is_alphabetic()).collect();
    if letters.iter().all(|c| c.is_uppercase()) {
        return replacement.to_uppercase();
    }
    if letters.iter().all(|c| c.is_lowercase()) {
        return replacement.to_lowercase();
    }
    let mut chars = replacement.chars();
    match chars.next() {
        Some(first) => {
            let mut out = first.to_uppercase().to_string();
            out.push_str(&chars.as_str().to_lowercase());
            out
        }
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_and_scopes_matches() {
        let text = "foo bar foo baz foo";
        let hits = find_ranges(text, "foo", true, false, false, None).unwrap();
        assert_eq!(hits.len(), 3);
        let scoped = find_ranges(text, "foo", true, false, false, Some(&(8..15))).unwrap();
        assert_eq!(scoped, vec![8..11]);
    }

    #[test]
    fn replaces_with_capture_and_preserved_case() {
        let text = "Title title";
        let edits =
            replace_all_edits(text, "(t)itle", false, false, true, None, "${1}EST", true).unwrap();
        assert_eq!(edits[0].1, "Test");
        assert_eq!(edits[1].1, "test");
    }
}
