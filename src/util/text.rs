//! Text hygiene for anything that came from an LLM or a user upload.

/// Remove anything that looks like an HTML tag. AI output is derived from untrusted
/// documents, and the old frontend rendered it with `v-html`; the frontend must still
/// escape, but the API never stores markup either (defence in depth).
pub fn strip_html(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for (i, &c) in chars.iter().enumerate() {
        if in_tag {
            if c == '>' {
                in_tag = false;
            }
            continue;
        }
        // Only `<` followed by a letter, `/`, `!` or `?` can start a tag. A bare `<` as in
        // "x < y" is study content (maths!) and a browser would not parse it as markup either.
        if c == '<' && chars.get(i + 1).is_some_and(|n| n.is_ascii_alphabetic() || matches!(n, '/' | '!' | '?')) {
            in_tag = true;
        } else {
            out.push(c);
        }
    }
    // An unterminated tag swallows the rest of the text: the safe choice.
    out.replace('\0', "")
}

pub fn truncate_chars(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

/// Strip markup, trim and cap the length: the standard treatment for LLM and user text.
pub fn clean_text(s: &str, max: usize) -> String {
    truncate_chars(strip_html(s).trim(), max)
}

/// Titles come from client-supplied filenames: keep them printable and short.
pub fn clean_title(raw: &str) -> String {
    let stem = raw.rsplit_once('.').map(|(s, _)| s).unwrap_or(raw);
    let cleaned: String = strip_html(stem)
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        "Untitled document".to_string()
    } else {
        truncate_chars(cleaned, 200)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_tags() {
        assert_eq!(strip_html("a <img src=x onerror=alert(1)> b"), "a  b");
        assert_eq!(strip_html("<script>x</script>hi"), "xhi");
        assert_eq!(strip_html("5 < 6 and 7 > 3"), "5 < 6 and 7 > 3");
        assert_eq!(strip_html("<<script>x"), "<x");
        assert_eq!(strip_html("plain"), "plain");
    }

    #[test]
    fn titles() {
        assert_eq!(clean_title("Lecture 1.pdf"), "Lecture 1");
        assert_eq!(clean_title("<b>x</b>.pdf"), "x");
        assert_eq!(clean_title(".pdf"), "Untitled document");
    }
}
