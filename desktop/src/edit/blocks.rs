pub fn delete_image_block(text: &str, pos: usize) -> Option<(String, usize)> {
    let range = crate::doc::image_block_at(text, pos)?;
    let mut start = range.start;
    let mut end = range.end;
    if end < text.len() && text.as_bytes()[end] == b'\n' {
        end += 1;
        if end < text.len() && text.as_bytes()[end] == b'\n' {
            end += 1;
        }
    } else if start > 0 && text.as_bytes()[start - 1] == b'\n' {
        start -= 1;
    }
    let mut out = String::with_capacity(text.len());
    out.push_str(&text[..start]);
    out.push_str(&text[end..]);
    let len = out.len();
    Some((out, start.min(len)))
}
