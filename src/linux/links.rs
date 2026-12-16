//! Web link validation shared by the importers and the Linux editor.
//! Only a deliberate user action can launch a URL.

pub fn valid(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    (scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http"))
        && !host.is_empty()
        && !host.contains('@')
        && url.len() <= 4096
        && !url.contains(['"', '\\', '<', '>', '{', '}'])
        && !url.chars().any(|c| {
            c.is_control()
                || c.is_whitespace()
                || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
}
pub fn instruction(url: &str) -> String {
    format!("HYPERLINK \"{url}\"")
}

#[test]
fn link_validation() {
    assert!(valid("https://example.com/a?b#c"));
    assert!(!valid("javascript:alert(1)"));
    assert!(!valid("https://user@example.com"));
    assert!(!valid("file:///etc/passwd"));
}
