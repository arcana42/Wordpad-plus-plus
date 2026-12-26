//! What `sanitize-filename` does, without the regular expression engine.
#[derive(Clone)]
pub struct Options<'a> {
    pub windows: bool,
    pub truncate: bool,
    pub replacement: &'a str,
}
pub fn sanitize_with_options<S: AsRef<str>>(name: S, options: Options) -> String {
    let mut out = String::new();
    for c in name.as_ref().chars() {
        if matches!(c, '/' | '?' | '<' | '>' | '\\' | ':' | '*' | '|' | '"' | '\0'..='\x1f' | '\u{80}'..='\u{9f}') {
            out.push_str(options.replacement);
        } else {
            out.push(c);
        }
    }
    if !out.is_empty() && out.chars().all(|c| c == '.') {
        out = options.replacement.into();
    }
    if options.windows {
        let stem = out.split('.').next().unwrap_or_default().to_ascii_lowercase();
        let port = |p: &str| stem.strip_prefix(p).is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit());
        if !out.contains('\n') && (matches!(stem.as_str(), "con" | "prn" | "aux" | "nul") || port("com") || port("lpt")) {
            out = options.replacement.into();
        }
        let kept = out.trim_end_matches(['.', ' ']).len();
        if kept < out.len() {
            out.truncate(kept);
            out.push_str(options.replacement);
        }
    }
    if options.truncate && out.len() > 255 {
        let end = (0..=255).rev().find(|&i| out.is_char_boundary(i)).unwrap_or(0);
        out.truncate(end);
    }
    out
}
impl Default for Options<'_> {
    fn default() -> Self {
        Self { windows: cfg!(windows), truncate: true, replacement: "" }
    }
}
