//! 富文本剪贴板：HTML → Markdown（粘贴）与 Markdown → HTML（复制）。
//!
//! 这里实现一个足够用于网页 / Word / 文档工具复制内容的轻量 HTML 解析与转换，
//! 不引入 DOM / 浏览器依赖，保持内核纯 Rust、可单测。

#[derive(Clone, Debug)]
enum Node {
    Text(String),
    Element(Element),
}

#[derive(Clone, Debug)]
struct Element {
    tag: String,
    attrs: Vec<(String, String)>,
    children: Vec<Node>,
}

impl Element {
    fn new(tag: &str) -> Self {
        Self {
            tag: tag.to_ascii_lowercase(),
            attrs: Vec::new(),
            children: Vec::new(),
        }
    }

    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

fn is_void_tag(tag: &str) -> bool {
    matches!(
        tag,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn is_block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "dd"
            | "div"
            | "dl"
            | "dt"
            | "fieldset"
            | "figcaption"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hr"
            | "li"
            | "main"
            | "nav"
            | "ol"
            | "p"
            | "pre"
            | "section"
            | "table"
            | "ul"
    )
}

fn is_skip_tag(tag: &str) -> bool {
    matches!(
        tag,
        "audio"
            | "button"
            | "canvas"
            | "embed"
            | "head"
            | "iframe"
            | "input"
            | "link"
            | "meta"
            | "noscript"
            | "object"
            | "script"
            | "select"
            | "style"
            | "svg"
            | "template"
            | "textarea"
            | "video"
    )
}

fn parse_html(html: &str) -> Element {
    let bytes = html.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut stack: Vec<Element> = vec![Element::new("#root")];
    let mut text = String::new();

    let flush_text = |text: &mut String, stack: &mut Vec<Element>| {
        if !text.is_empty() {
            stack
                .last_mut()
                .unwrap()
                .children
                .push(Node::Text(decode_entities(text)));
            text.clear();
        }
    };

    while i < len {
        if bytes[i] != b'<' {
            let ch = html[i..].chars().next().unwrap();
            text.push(ch);
            i += ch.len_utf8();
            continue;
        }
        // 注释 / doctype / 处理指令
        if html[i..].starts_with("<!--") {
            if let Some(rel) = html[i + 4..].find("-->") {
                i += 4 + rel + 3;
            } else {
                break;
            }
            continue;
        }
        if html[i..].starts_with("<!") || html[i..].starts_with("<?") {
            if let Some(rel) = html[i..].find('>') {
                i += rel + 1;
            } else {
                break;
            }
            continue;
        }
        if html[i..].starts_with("</") {
            flush_text(&mut text, &mut stack);
            let start = i + 2;
            let mut end = start;
            while end < len && !bytes[end].is_ascii_whitespace() && bytes[end] != b'>' {
                end += 1;
            }
            let tag = html[start..end].to_ascii_lowercase();
            while let Some(rel) = html[end..].find('>') {
                i = end + rel + 1;
                break;
            }
            if i <= end {
                i = len;
            }
            if stack.len() > 1 {
                while stack.len() > 1 {
                    let el = stack.pop().unwrap();
                    let matched = el.tag == tag;
                    stack.last_mut().unwrap().children.push(Node::Element(el));
                    if matched {
                        break;
                    }
                }
            }
            continue;
        }

        // 开始标签
        let mut end = i + 1;
        while end < len
            && !bytes[end].is_ascii_whitespace()
            && bytes[end] != b'>'
            && bytes[end] != b'/'
        {
            end += 1;
        }
        if end == i + 1 || !bytes[i + 1].is_ascii_alphabetic() {
            text.push('<');
            i += 1;
            continue;
        }
        flush_text(&mut text, &mut stack);
        let tag = html[i + 1..end].to_ascii_lowercase();
        i = end;
        let mut el = Element::new(&tag);
        let mut self_closing = false;
        while i < len {
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= len {
                break;
            }
            if bytes[i] == b'>' {
                i += 1;
                break;
            }
            if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'>' {
                self_closing = true;
                i += 2;
                break;
            }
            let name_start = i;
            while i < len
                && !bytes[i].is_ascii_whitespace()
                && bytes[i] != b'='
                && bytes[i] != b'>'
                && bytes[i] != b'/'
            {
                i += 1;
            }
            if i == name_start {
                i += 1;
                continue;
            }
            let name = html[name_start..i].to_ascii_lowercase();
            while i < len && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            let mut value = String::new();
            if i < len && bytes[i] == b'=' {
                i += 1;
                while i < len && bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                if i < len && (bytes[i] == b'"' || bytes[i] == b'\'') {
                    let quote = bytes[i];
                    i += 1;
                    let value_start = i;
                    while i < len && bytes[i] != quote {
                        i += 1;
                    }
                    value = decode_entities(&html[value_start..i]);
                    if i < len {
                        i += 1;
                    }
                } else {
                    let value_start = i;
                    while i < len && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                        i += 1;
                    }
                    value = decode_entities(&html[value_start..i]);
                }
            }
            el.attrs.push((name, value));
        }

        // script / style 内容不是正文，跳过到闭合标签
        if matches!(tag.as_str(), "script" | "style") {
            let close = format!("</{tag}");
            let lower_rest = html[i..].to_ascii_lowercase();
            if let Some(rel) = lower_rest.find(&close) {
                let after_close = i + rel + close.len();
                if let Some(gt) = html[after_close..].find('>') {
                    i = after_close + gt + 1;
                } else {
                    i = len;
                }
            } else {
                i = len;
            }
            continue;
        }

        if self_closing || is_void_tag(&tag) {
            stack.last_mut().unwrap().children.push(Node::Element(el));
        } else {
            stack.push(el);
        }
    }
    flush_text(&mut text, &mut stack);
    while stack.len() > 1 {
        let el = stack.pop().unwrap();
        stack.last_mut().unwrap().children.push(Node::Element(el));
    }
    stack.pop().unwrap()
}

fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    while i < text.len() {
        let ch = text[i..].chars().next().unwrap();
        if ch == '&' {
            if let Some(rel) = text[i..].find(';') {
                let candidate = &text[i + 1..i + rel];
                if candidate.len() <= 16
                    && let Some(decoded) = decode_entity(candidate)
                {
                    out.push_str(&decoded);
                    i += rel + 1;
                    continue;
                }
            }
        }
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn decode_entity(name: &str) -> Option<String> {
    if let Some(hex) = name.strip_prefix("#x").or_else(|| name.strip_prefix("#X")) {
        let value = u32::from_str_radix(hex, 16).ok()?;
        return char::from_u32(value).map(|c| c.to_string());
    }
    if let Some(dec) = name.strip_prefix('#') {
        let value = dec.parse::<u32>().ok()?;
        return char::from_u32(value).map(|c| c.to_string());
    }
    let value = match name {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" => "\"",
        "apos" | "#39" => "'",
        "nbsp" => "\u{00a0}",
        "copy" => "©",
        "reg" => "®",
        "hellip" => "…",
        "mdash" => "—",
        "ndash" => "–",
        "ldquo" => "“",
        "rdquo" => "”",
        "lsquo" => "‘",
        "rsquo" => "’",
        _ => return None,
    };
    Some(value.to_owned())
}

fn text_content(el: &Element) -> String {
    let mut out = String::new();
    for child in &el.children {
        match child {
            Node::Text(text) => out.push_str(text),
            Node::Element(child) => out.push_str(&text_content(child)),
        }
    }
    out
}

/// 把一个 HTML 片段转成 Markdown。
pub fn html_to_markdown(html: &str) -> String {
    if html.trim().is_empty() {
        return String::new();
    }
    let doc = parse_html(html);
    let out = blocks(&doc, 0).join("\n\n");
    out.trim().to_owned()
}

/// 把 Markdown 片段转成可直接放进剪贴板 `text/html` 的 HTML 片段。
pub fn markdown_to_html(src: &str) -> String {
    markdown::MarkdownParser::gfm().parse(src).to_html(src)
}

/// 判断剪贴板里的 HTML 是否比纯文本多出值得转换的结构。
///
/// VSCode / 终端复制文本时也会附带一个 `<div>` 包裹的 HTML 副本；如果只有普通文本
/// 与换行，直接走纯文本粘贴，避免把每行拆成不同段落。
pub fn looks_like_rich_html(html: &str, plain_text: &str) -> bool {
    if html.trim().is_empty() {
        return false;
    }
    if plain_text.is_empty() {
        return true;
    }
    const RICH: &[&str] = &[
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "p",
        "ul",
        "ol",
        "table",
        "blockquote",
        "pre",
        "strong",
        "b",
        "em",
        "i",
        "a",
        "img",
        "code",
        "del",
        "s",
    ];
    let bytes = html.as_bytes();
    for (idx, _) in html.match_indices('<') {
        let mut i = idx + 1;
        if i < bytes.len() && bytes[i] == b'/' {
            i += 1;
        }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_alphanumeric() {
            i += 1;
        }
        if i == start {
            continue;
        }
        let tag = html[start..i].to_ascii_lowercase();
        if RICH.contains(&tag.as_str()) {
            return true;
        }
    }
    false
}

/// 去掉 Windows `CF_HTML` 头，只保留片段正文。
pub fn clipboard_html_fragment(raw: &str) -> String {
    fn header_value(raw: &str, key: &str) -> Option<usize> {
        let key_lower = key.to_ascii_lowercase();
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.to_ascii_lowercase().starts_with(&key_lower) {
                return trimmed[key.len()..].trim().parse::<usize>().ok();
            }
        }
        None
    }
    if let (Some(start), Some(end)) = (
        header_value(raw, "StartFragment:"),
        header_value(raw, "EndFragment:"),
    ) && start <= end
        && end <= raw.len()
        && raw.is_char_boundary(start)
        && raw.is_char_boundary(end)
    {
        return raw[start..end].to_owned();
    }
    raw.to_owned()
}

fn blocks(node: &Element, indent: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut inline = String::new();
    let flush = |inline: &mut String, out: &mut Vec<String>| {
        let text = normalize_paragraph(inline);
        if !text.is_empty() {
            out.push(text);
        }
        inline.clear();
    };
    for child in &node.children {
        match child {
            Node::Text(text) => inline.push_str(&escape_text(&collapse(text))),
            Node::Element(el) => {
                let tag = el.tag.as_str();
                if is_skip_tag(tag) {
                    continue;
                }
                if tag == "br" {
                    inline.push_str("\\\n");
                    continue;
                }
                if is_block_tag(tag) {
                    flush(&mut inline, &mut out);
                    out.extend(block_of(el, indent));
                } else {
                    inline.push_str(&inline_of(el));
                }
            }
        }
    }
    flush(&mut inline, &mut out);
    out.retain(|s| !s.is_empty());
    out
}

fn block_of(el: &Element, indent: usize) -> Vec<String> {
    let tag = el.tag.as_str();
    if let Some(level) = match tag {
        "h1" => Some(1),
        "h2" => Some(2),
        "h3" => Some(3),
        "h4" => Some(4),
        "h5" => Some(5),
        "h6" => Some(6),
        _ => None,
    } {
        let text = normalize_paragraph(&inline_of_children(el));
        return if text.is_empty() {
            Vec::new()
        } else {
            vec![format!("{} {text}", "#".repeat(level))]
        };
    }
    match tag {
        "hr" => vec!["---".to_owned()],
        "pre" => code_block(el).into_iter().collect(),
        "blockquote" => {
            let inner = blocks(el, indent);
            if inner.is_empty() {
                return Vec::new();
            }
            vec![
                inner
                    .join("\n\n")
                    .split('\n')
                    .map(|line| {
                        if line.is_empty() {
                            ">".to_owned()
                        } else {
                            format!("> {line}")
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n"),
            ]
        }
        "ul" => vec![list_block(el, false, indent)],
        "ol" => vec![list_block(el, true, indent)],
        "table" => table_block(el).into_iter().collect(),
        "dl" => definition_list(el).into_iter().collect(),
        _ => blocks(el, indent),
    }
}

fn inline_of(el: &Element) -> String {
    let tag = el.tag.as_str();
    if matches!(tag, "h1" | "h2" | "h3" | "h4" | "h5" | "h6") || (is_block_tag(tag) && tag != "li")
    {
        return blocks(el, 0).join(" ");
    }
    match tag {
        "br" => "\\\n".to_owned(),
        "strong" | "b" => wrap("**", &inline_of_children(el)),
        "em" | "i" => wrap("*", &inline_of_children(el)),
        "del" | "s" | "strike" => wrap("~~", &inline_of_children(el)),
        "u" | "ins" => wrap_pair("<u>", "</u>", &inline_of_children(el)),
        "code" => code_span(&text_content(el)),
        "a" => {
            let href = safe_url(el.attr("href").unwrap_or(""), false);
            let text = normalize_inline(&inline_of_children(el));
            if href.is_empty() {
                text
            } else {
                let label = if text.is_empty() {
                    escape_text(&href)
                } else {
                    text
                };
                format!("[{label}]({})", escape_destination(&href))
            }
        }
        "img" => {
            let src = safe_url(el.attr("src").unwrap_or(""), true);
            if src.is_empty() {
                String::new()
            } else {
                let alt = escape_text(el.attr("alt").unwrap_or(""));
                format!("![{alt}]({})", escape_destination(&src))
            }
        }
        _ => inline_of_children(el),
    }
}

fn inline_of_children(el: &Element) -> String {
    let mut out = String::new();
    for child in &el.children {
        match child {
            Node::Text(text) => out.push_str(&escape_text(&collapse(text))),
            Node::Element(el) => {
                if is_skip_tag(el.tag.as_str()) {
                    continue;
                }
                out.push_str(&inline_of(el));
            }
        }
    }
    out
}

fn list_block(list: &Element, ordered: bool, indent: usize) -> String {
    let items: Vec<&Element> = list
        .children
        .iter()
        .filter_map(|child| match child {
            Node::Element(el) if el.tag == "li" => Some(el),
            _ => None,
        })
        .collect();
    if items.is_empty() {
        return String::new();
    }
    let start = if ordered {
        list.attr("start")
            .and_then(|value| value.trim().parse::<usize>().ok())
            .unwrap_or(1)
    } else {
        1
    };
    let pad = " ".repeat(indent);
    let mut out_lines: Vec<String> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let marker = if ordered {
            format!("{}. ", start + index)
        } else {
            "- ".to_owned()
        };
        let content_indent = " ".repeat(indent + marker.len());
        let parts = blocks(item, indent + marker.len());
        if parts.is_empty() {
            out_lines.push(format!("{pad}{marker}").trim_end().to_owned());
            continue;
        }
        let first_lines: Vec<&str> = parts[0].split('\n').collect();
        let mut block = format!(
            "{pad}{marker}{}",
            first_lines.first().copied().unwrap_or("")
        );
        for line in first_lines.iter().skip(1) {
            block.push('\n');
            block.push_str(&content_indent);
            block.push_str(line);
        }
        for part in parts.iter().skip(1) {
            if is_list_text(part) {
                block.push('\n');
                block.push_str(part);
            } else {
                block.push_str("\n\n");
                block.push_str(&content_indent);
                block.push_str(&part.replace('\n', &format!("\n{content_indent}")));
            }
        }
        out_lines.push(block);
    }
    out_lines.join("\n")
}

fn is_list_text(text: &str) -> bool {
    let t = text.trim_start();
    if t.starts_with("- ") || t.starts_with("* ") || t.starts_with("+ ") {
        return true;
    }
    let digits = t.bytes().take_while(|b| b.is_ascii_digit()).count();
    digits > 0 && t[digits..].starts_with(". ") && digits <= 9
}

fn table_block(table: &Element) -> Option<String> {
    let mut rows: Vec<&Element> = Vec::new();
    collect_rows(table, &mut rows);
    if rows.is_empty() {
        return None;
    }
    let first_cells = table_cells(rows[0]);
    if first_cells.is_empty() {
        return None;
    }
    let has_header = first_cells.iter().any(|cell| cell.tag == "th");
    let header = has_header.then(|| rows[0]);
    let body: Vec<&Element> = if has_header {
        rows.iter().skip(1).copied().collect()
    } else {
        rows.clone()
    };
    let width = rows
        .iter()
        .map(|row| table_cells(row).len())
        .max()
        .unwrap_or(0);
    let aligns: Vec<&str> = (0..width)
        .map(|index| {
            let source = header.unwrap_or(rows[0]);
            let cells = table_cells(source);
            cells.get(index).map(|cell| cell_align(cell)).unwrap_or("")
        })
        .collect();
    let line = |cells: Vec<&Element>| -> String {
        let mut padded = Vec::with_capacity(width);
        for index in 0..width {
            let text = cells
                .get(index)
                .map(|cell| cell_text(cell))
                .unwrap_or_default();
            padded.push(text.replace('|', "\\|"));
        }
        format!("| {} |", padded.join(" | "))
    };
    let mut out = Vec::new();
    out.push(line(if let Some(header) = header {
        table_cells(header)
    } else {
        Vec::new()
    }));
    out.push(format!(
        "| {} |",
        aligns
            .iter()
            .map(|align| if align.is_empty() { "---" } else { align })
            .collect::<Vec<_>>()
            .join(" | ")
    ));
    for row in body {
        out.push(line(table_cells(row)));
    }
    Some(out.join("\n"))
}

fn table_cells(row: &Element) -> Vec<&Element> {
    row.children
        .iter()
        .filter_map(|child| match child {
            Node::Element(el) if el.tag == "th" || el.tag == "td" => Some(el),
            _ => None,
        })
        .collect()
}

fn collect_rows<'a>(el: &'a Element, rows: &mut Vec<&'a Element>) {
    for child in &el.children {
        if let Node::Element(child) = child {
            if child.tag == "table" {
                continue;
            }
            if child.tag == "tr" {
                rows.push(child);
            } else {
                collect_rows(child, rows);
            }
        }
    }
}

fn cell_text(cell: &Element) -> String {
    let text = blocks(cell, 0).join(" ").replace("\\\n", " ");
    normalize_paragraph(&text).replace('\n', " ")
}

fn cell_align(cell: &Element) -> &'static str {
    let mut align = cell.attr("align").unwrap_or("").trim().to_ascii_lowercase();
    if align.is_empty()
        && let Some(style) = cell.attr("style")
    {
        let lower = style.to_ascii_lowercase();
        if let Some(pos) = lower.find("text-align") {
            let rest = &lower[pos + "text-align".len()..];
            if let Some(colon) = rest.find(':') {
                align = rest[colon + 1..]
                    .split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_owned();
            }
        }
    }
    match align.as_str() {
        "center" => ":---:",
        "right" => "---:",
        _ => "",
    }
}

fn definition_list(list: &Element) -> Option<String> {
    let mut lines: Vec<String> = Vec::new();
    for child in &list.children {
        if let Node::Element(el) = child {
            if el.tag == "dt" {
                let term = normalize_paragraph(&inline_of_children(el));
                if !term.is_empty() {
                    lines.push(format!("**{term}**"));
                }
            } else if el.tag == "dd" {
                let text = normalize_paragraph(&blocks(el, 0).join(" "));
                if !text.is_empty() {
                    lines.push(text);
                }
            }
        }
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

fn code_block(pre: &Element) -> Option<String> {
    let code = find_descendant(pre, "code").unwrap_or(pre);
    let text = text_content(code).replace("\r\n", "\n").replace('\r', "\n");
    let text = text.trim_end_matches('\n').to_owned();
    if text.is_empty() {
        return None;
    }
    let language = language_of(code);
    let fence = "`".repeat((longest_run(&text, '`') + 1).max(3));
    Some(format!("{fence}{language}\n{text}\n{fence}"))
}

fn find_descendant<'a>(el: &'a Element, tag: &str) -> Option<&'a Element> {
    for child in &el.children {
        if let Node::Element(child) = child {
            if child.tag == tag {
                return Some(child);
            }
            if let Some(found) = find_descendant(child, tag) {
                return Some(found);
            }
        }
    }
    None
}

fn language_of(code: &Element) -> String {
    let class = code.attr("class").unwrap_or("");
    for token in class.split_whitespace() {
        let lang = token
            .strip_prefix("language-")
            .or_else(|| token.strip_prefix("lang-"));
        if let Some(lang) = lang
            && !lang.is_empty()
            && lang
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '#' | '.' | '-'))
        {
            return lang.to_owned();
        }
    }
    String::new()
}

fn code_span(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let fence = "`".repeat((longest_run(text, '`') + 1).max(1));
    let padded = if text.starts_with('`') || text.ends_with('`') {
        format!(" {text} ")
    } else {
        text.to_owned()
    };
    format!("{fence}{padded}{fence}")
}

fn longest_run(text: &str, ch: char) -> usize {
    let mut max = 0usize;
    let mut run = 0usize;
    for current in text.chars() {
        if current == ch {
            run += 1;
            max = max.max(run);
        } else {
            run = 0;
        }
    }
    max
}

fn wrap(marker: &str, text: &str) -> String {
    wrap_pair(marker, marker, text)
}

fn wrap_pair(open: &str, close: &str, text: &str) -> String {
    let inner = normalize_inline(text);
    if inner.is_empty() {
        String::new()
    } else {
        format!("{open}{inner}{close}")
    }
}

fn normalize_inline(text: &str) -> String {
    let compressed = compress_whitespace(text);
    let mut out = String::new();
    let mut whitespace = String::new();
    for ch in compressed.chars() {
        if ch.is_whitespace() {
            whitespace.push(ch);
        } else {
            if !whitespace.is_empty() {
                if whitespace.contains('\n') {
                    out.push('\n');
                } else if !out.is_empty() {
                    out.push(' ');
                }
                whitespace.clear();
            }
            out.push(ch);
        }
    }
    if whitespace.contains('\n') {
        out.push('\n');
    }
    out.trim().to_owned()
}

fn normalize_paragraph(text: &str) -> String {
    let compressed = compress_whitespace(text);
    let trimmed_lines: Vec<&str> = compressed
        .split('\n')
        .map(|line| line.trim_end_matches([' ', '\t']))
        .collect();
    let mut joined = trimmed_lines.join("\n");
    while joined.contains("\n\n\n") {
        joined = joined.replace("\n\n\n", "\n\n");
    }
    escape_line_starts(joined.trim())
}

/// 压缩空白，但不碰行内代码跨度里的内容。
fn compress_whitespace(text: &str) -> String {
    let mut out = String::new();
    let mut last = 0usize;
    let mut i = 0usize;
    while i < text.len() {
        if text.as_bytes()[i] == b'`' {
            let run = text[i..].bytes().take_while(|b| *b == b'`').count();
            let fence = &text[i..i + run];
            if let Some(rel) = text[i + run..].find(fence) {
                let end = i + run + rel + run;
                out.push_str(&collapse_spaces_tabs(&text[last..i]));
                out.push_str(&text[i..end]);
                last = end;
                i = end;
                continue;
            }
            i += run;
            continue;
        }
        i += text[i..].chars().next().map(char::len_utf8).unwrap_or(1);
    }
    out.push_str(&collapse_spaces_tabs(&text[last..]));
    out
}

fn collapse_spaces_tabs(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut spaces = 0usize;
    for ch in text.chars() {
        if ch == ' ' || ch == '\t' {
            spaces += 1;
        } else {
            if spaces >= 2 {
                out.push(' ');
            } else {
                for _ in 0..spaces {
                    out.push(' ');
                }
            }
            spaces = 0;
            out.push(ch);
        }
    }
    if spaces >= 2 {
        out.push(' ');
    } else {
        for _ in 0..spaces {
            out.push(' ');
        }
    }
    out
}

fn escape_line_starts(text: &str) -> String {
    let lines: Vec<String> = text
        .split('\n')
        .map(|line| {
            let pad_len = line
                .bytes()
                .take_while(|b| *b == b' ' || *b == b'\t')
                .count();
            let pad = &line[..pad_len];
            let rest = &line[pad_len..];
            let trimmed = rest.trim_end_matches([' ', '\t']);
            let tail = &rest[trimmed.len()..];
            if trimmed.len() >= 3 && trimmed.chars().all(|c| c == '-' || c == '=') {
                return format!("{pad}\\{trimmed}{tail}");
            }
            if let Some(after) = rest.strip_prefix('#') {
                let hashes = 1 + rest[1..].bytes().take_while(|b| *b == b'#').count();
                let marker = &rest[..hashes];
                let tail_after = &rest[hashes..];
                if hashes <= 6
                    && (tail_after.is_empty()
                        || tail_after.starts_with(' ')
                        || tail_after.starts_with('\t'))
                {
                    return format!("{pad}\\{marker}{tail_after}");
                }
                let _ = after;
            }
            if let Some(after) = rest.strip_prefix('-').or_else(|| rest.strip_prefix('+')) {
                if after.is_empty() || after.starts_with(' ') || after.starts_with('\t') {
                    let first = &rest[..1];
                    return format!("{pad}\\{first}{after}");
                }
            }
            let digits = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
            if digits > 0 && digits <= 9 {
                if let Some(punct) = rest.as_bytes().get(digits).copied() {
                    if punct == b'.' || punct == b')' {
                        let after = &rest[digits + 1..];
                        if after.is_empty() || after.starts_with(' ') || after.starts_with('\t') {
                            return format!("{pad}{}\\{}{}", &rest[..digits], punct as char, after);
                        }
                    }
                }
            }
            line.to_owned()
        })
        .collect();
    lines.join("\n")
}

fn collapse(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_ws = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !in_ws {
                out.push(' ');
                in_ws = true;
            }
        } else {
            out.push(ch);
            in_ws = false;
        }
    }
    out
}

fn escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if matches!(ch, '\\' | '`' | '*' | '[' | ']' | '<' | '>' | '_' | '~') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn escape_destination(url: &str) -> String {
    if url
        .chars()
        .any(|c| c.is_whitespace() || matches!(c, '(' | ')' | '<' | '>'))
    {
        format!("<{}>", url.replace('<', "%3C").replace('>', "%3E"))
    } else {
        url.to_owned()
    }
}

fn safe_url(raw: &str, image: bool) -> String {
    let url = raw.trim();
    if url.is_empty() {
        return String::new();
    }
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("javascript:") || lower.starts_with("vbscript:") {
        return String::new();
    }
    if lower.starts_with("data:") {
        if !image {
            return String::new();
        }
        let rest = lower.strip_prefix("data:image/").unwrap_or("");
        let valid = rest.starts_with("png;")
            || rest.starts_with("jpeg;")
            || rest.starts_with("jpg;")
            || rest.starts_with("gif;")
            || rest.starts_with("webp;");
        if !valid {
            return String::new();
        }
    }
    url.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn md(html: &str) -> String {
        html_to_markdown(html)
    }

    #[test]
    fn block_structure() {
        assert_eq!(md("<h1>标题</h1><h3>小节</h3>"), "# 标题\n\n### 小节");
        assert_eq!(
            md("<p>第一段   有空格</p>\n<p>第二段</p>"),
            "第一段 有空格\n\n第二段"
        );
        assert_eq!(md("<p>甲<br>乙</p>"), "甲\\\n乙");
        assert_eq!(
            md("<blockquote><p>甲</p><p>乙</p></blockquote>"),
            "> 甲\n>\n> 乙"
        );
        assert_eq!(md("<hr>"), "---");
        assert_eq!(
            md("<p>前<script>alert(1)</script><style>p{}</style>后</p>"),
            "前后"
        );
        assert_eq!(md("<p><span>甲</span><font>乙</font></p>"), "甲乙");
    }

    #[test]
    fn inline_formatting() {
        assert_eq!(
            md("<p><strong>粗</strong><em>斜</em><del>删</del><code>a`b</code></p>"),
            "**粗***斜*~~删~~``a`b``"
        );
        assert_eq!(
            md("<p><b><u>粗下划线</u></b><ins>插入</ins></p>"),
            "**<u>粗下划线</u>**<u>插入</u>"
        );
        assert_eq!(
            md(
                "<p><a href=\"https://example.com/a_(b)\">链</a><a href=\"javascript:alert(1)\">坏</a></p>"
            ),
            "[链](<https://example.com/a_(b)>)坏"
        );
        assert_eq!(
            md("<p><img src=\"img/a.png\" alt=\"图\"></p>"),
            "![图](img/a.png)"
        );
        assert_eq!(
            md("<p><img src=\"data:image/png;base64,AAA\" alt=\"图\"></p>"),
            "![图](data:image/png;base64,AAA)"
        );
        assert_eq!(
            md("<p><img src=\"javascript:alert(1)\" alt=\"图\"></p>"),
            ""
        );
        assert_eq!(md("<p>2*3 和 [x]</p>"), "2\\*3 和 \\[x\\]");
    }

    #[test]
    fn line_start_escaping_and_code() {
        assert_eq!(md("<div># 标题</div>"), "\\# 标题");
        assert_eq!(md("<div>- 条目</div>"), "\\- 条目");
        assert_eq!(md("<div>1. 列表</div>"), "1\\. 列表");
        assert_eq!(md("<p>甲<br># 不是标题</p>"), "甲\\\n\\# 不是标题");
        assert_eq!(md("<p>正文带 # 号 a-b</p>"), "正文带 # 号 a-b");
        assert_eq!(md("<p>_斜体_</p>"), "\\_斜体\\_");
        assert_eq!(md("<p>~~删除~~</p>"), "\\~\\~删除\\~\\~");
        assert_eq!(md("<div>---</div>"), "\\---");
        assert_eq!(md("<p>a -- b</p>"), "a -- b");
        assert_eq!(md("<p><code>a  b</code></p>"), "`a  b`");
        assert_eq!(md("<p>前<code>x\t\ty</code>后</p>"), "前`x\t\ty`后");
        assert_eq!(
            md("<p><span>a </span><span> b</span> <code>c  d</code></p>"),
            "a b `c  d`"
        );
    }

    #[test]
    fn lists_and_code_blocks() {
        assert_eq!(md("<ul><li>甲</li><li>乙</li></ul>"), "- 甲\n- 乙");
        assert_eq!(
            md("<ol start=\"3\"><li>甲</li><li>乙</li></ol>"),
            "3. 甲\n4. 乙"
        );
        assert_eq!(
            md("<ul><li>甲<ul><li>子</li></ul></li><li>乙</li></ul>"),
            "- 甲\n  - 子\n- 乙"
        );
        assert_eq!(
            md("<ul><li><p>段一</p><p>段二</p><ul><li>子</li></ul></li></ul>"),
            "- 段一\n\n  段二\n  - 子"
        );
        assert_eq!(
            md("<ol start=\"0\"><li>零</li><li>一</li></ol>"),
            "0. 零\n1. 一"
        );
        assert_eq!(
            md("<pre><code class=\"language-js\">if (a) {\n  b();\n}</code></pre>"),
            "```js\nif (a) {\n  b();\n}\n```"
        );
        assert_eq!(md("<pre><code>a```b</code></pre>"), "````\na```b\n````");
    }

    #[test]
    fn tables() {
        assert_eq!(
            md(
                "<table><tr><th>甲</th><th align=\"center\">乙</th><th style=\"text-align:right\">丙</th></tr><tr><td>1</td><td>2</td><td>3</td></tr></table>"
            ),
            "| 甲 | 乙 | 丙 |\n| --- | :---: | ---: |\n| 1 | 2 | 3 |"
        );
        assert_eq!(
            md("<table><tr><td>甲</td><td>乙</td></tr></table>"),
            "|  |  |\n| --- | --- |\n| 甲 | 乙 |"
        );
        assert_eq!(
            md("<table><tr><th>a|b</th></tr><tr><td>c|d</td></tr></table>"),
            "| a\\|b |\n| --- |\n| c\\|d |"
        );
        assert_eq!(
            md("<table><tr><th>h</th></tr><tr><td>第一行<br>第二行</td></tr></table>"),
            "| h |\n| --- |\n| 第一行 第二行 |"
        );
    }

    #[test]
    fn markdown_to_html_keeps_semantic_blocks_and_inline() {
        let html = markdown_to_html("# 标题\n\n**粗体** 和 [链接](https://example.com)\n\n- 项");
        assert!(html.contains("<h1>标题</h1>"));
        assert!(html.contains("<strong>粗体</strong>"));
        assert!(html.contains("<a href=\"https://example.com\">链接</a>"));
        assert!(html.contains("<li>项</li>"));
    }

    #[test]
    fn rich_html_detection_and_cf_html() {
        assert!(looks_like_rich_html("<p>正文</p>", "正文"));
        assert!(!looks_like_rich_html(
            "<div>第一行</div><div>第二行</div>",
            "第一行\n第二行"
        ));
        assert!(looks_like_rich_html("<div>只有 HTML</div>", ""));
        let template = "Version:0.9\r\nStartHTML:0000000000\r\nEndHTML:0000000000\r\nStartFragment:0000000000\r\nEndFragment:0000000000\r\n<html><body><p>hello</p></body></html>";
        let start = template.find("<p>").unwrap();
        let end = start + "<p>hello</p>".len();
        let raw = template
            .replace(
                "StartFragment:0000000000",
                &format!("StartFragment:{start:010}"),
            )
            .replace("EndFragment:0000000000", &format!("EndFragment:{end:010}"));
        assert_eq!(clipboard_html_fragment(&raw), "<p>hello</p>");
    }
}
