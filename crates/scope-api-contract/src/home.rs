use std::collections::{BTreeMap, BTreeSet};

contract_types! {
    pub struct HomeResponse {
        pub version: u64,
        pub html: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub daily_merges: Option<BTreeMap<String, u64>>,
    }

    #[serde(deny_unknown_fields)]
    pub struct PublishHome {
        pub expected_version: u64,
        #[serde(deserialize_with = "serde::Deserialize::deserialize")]
        pub html: Option<String>,
    }
}

pub const MAX_HOME_BYTES: usize = 32 * 1024;

pub const HOME_GUIDE: &str = r#"Write a repository home as an index.html fragment, up to 32 KiB, 512 elements and 10 levels.
Before publishing, preview the rendered home and refine the layout to fit the repository’s style and what the reader comes here to do.
Personal overrides the shared repository home for your account. Scope keeps the last five versions. Clearing removes the saved layouts for that target and reveals the next home, then Scope's standard view.
Every reader, including public visitors, can see shared home text and link targets. Draft them using only public inputs. Never include secrets, private titles or account details. Use native components for live, viewer-specific content.
Use literal text and paired section article div header footer nav h1 h2 h3 p small strong em span ul ol li tags. Use <hr/> for a divider.
Link with <a href="scope:requests">Review work</a>. Destinations: scope:code, scope:requests, scope:updates (search), scope:runs. Append /ID to requests, updates or runs for one item. Runs require access.
Optional inline style="display:flex;gap:12px". Use display:block|flex|grid, flex-direction:row|column, justify-content:start|center|end|space-between, align-items:start|center|end|stretch, text-align:left|center|right, font-weight:400|500|600|700, font-size:12px through 64px, gap, padding, margin-top, margin-bottom, border-radius (0px through 64px). Flex wraps. Use double quotes. No scripts, external URLs, forms, images or stylesheets.
For color and background-color, use theme tokens like style="color:var(--accent);background-color:var(--surface)" or #RRGGBB. Allowed tokens: --foreground, --background, --surface, --accent, --muted-foreground, --border. The accent token uses accent ink for text and a soft fill for backgrounds. Containers enclosing native components ignore both colors so controls stay legible.
Self-closing native components, once each outside text and links:
<scope-description/> <scope-shortcuts/> <scope-files/> <scope-readme/>
<scope-requests filter="needs-me" limit="5"/> <scope-updates limit="3"/> <scope-runs filter="failed" limit="5"/>
<scope-clone/> <scope-projection/>
Limits (1-9) and filters are optional. Runs show recent workflow runs in your own view. Needs-me requires sign-in.
Clone shows the reader's clone command with a copy button. Projection animates one repository projecting its public files into a public view. Both also work in request presentations.
Example:
<section><h1>Review desk</h1><scope-requests filter="needs-me"/><nav><a href="scope:requests">All requests</a><a href="scope:updates">Updates</a></nav></section>"#;

pub(crate) const SHARED_LAYOUT_COMPONENTS: &[&str] = &["clone", "projection"];

fn is_home_component(tag: &str) -> bool {
    tag.strip_prefix("scope-").is_some_and(|name| {
        matches!(
            name,
            "description" | "files" | "shortcuts" | "readme" | "updates" | "runs" | "requests"
        ) || SHARED_LAYOUT_COMPONENTS.contains(&name)
    })
}

pub(crate) fn is_layout_color(value: &str) -> bool {
    matches!(
        value,
        "var(--foreground)"
            | "var(--background)"
            | "var(--surface)"
            | "var(--accent)"
            | "var(--muted-foreground)"
            | "var(--border)"
    )
}

fn valid_style(style: &str) -> bool {
    style
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .all(|pair| {
            let Some((key, value)) = pair.split_once(':') else {
                return false;
            };
            let value = value.trim();
            match key.trim() {
                "display" => matches!(value, "flex" | "grid" | "block"),
                "flex-direction" => matches!(value, "column" | "row"),
                "align-items" => matches!(value, "start" | "center" | "end" | "stretch"),
                "justify-content" => matches!(value, "start" | "center" | "end" | "space-between"),
                "text-align" => matches!(value, "left" | "right" | "center"),
                "font-weight" => matches!(value, "400" | "500" | "600" | "700"),
                "color" | "background-color" => {
                    is_layout_color(value)
                        || (value.len() == 7
                            && value.starts_with('#')
                            && value[1..].bytes().all(|b| b.is_ascii_hexdigit()))
                }
                key @ ("font-size" | "padding" | "margin-top" | "margin-bottom" | "gap"
                | "border-radius") => {
                    let min = if key == "font-size" { 12 } else { 0 };
                    value.strip_suffix("px").is_some_and(|s| {
                        s.len() <= 2
                            && s.bytes().all(|b| b.is_ascii_digit())
                            && s.parse::<u8>().is_ok_and(|n| (min..=64).contains(&n))
                    })
                }
                _ => false,
            }
        })
}

fn valid_destination(href: &str) -> bool {
    let Some(path) = href.strip_prefix("scope:") else {
        return false;
    };
    match path.split_once('/') {
        None => matches!(path, "code" | "requests" | "updates" | "runs"),
        Some((kind @ ("requests" | "updates" | "runs"), id)) => {
            (1..=128).contains(&id.len())
                && id.bytes().all(|b| {
                    b.is_ascii_digit()
                        || (kind != "runs" && (b.is_ascii_alphabetic() || matches!(b, b'_' | b'-')))
                })
        }
        _ => false,
    }
}

fn check_attributes(tag: &str, mut rest: &str) -> Result<(), String> {
    let mut keys = BTreeSet::new();
    while !rest.trim().is_empty() {
        let Some((key, tail)) = rest.trim_start().split_once("=\"") else {
            return Err("Use double-quoted home attributes".into());
        };
        let Some((value, tail)) = tail.split_once('"') else {
            return Err("Missing closing quote".into());
        };
        let valid = match (tag, key) {
            ("a", "href") => valid_destination(value),
            ("scope-requests" | "scope-updates" | "scope-runs", "limit") => {
                matches!(value.as_bytes(), [b'1'..=b'9'])
            }
            ("scope-requests", "filter") => value == "needs-me",
            ("scope-runs", "filter") => value == "failed",
            (_, "style") if !tag.starts_with("scope-") => valid_style(value),
            _ => false,
        };
        if !valid || !keys.insert(key) {
            return Err(format!("Invalid or duplicate attribute on {tag}"));
        }
        rest = tail;
    }
    if tag == "a" && !keys.contains("href") {
        return Err("Supply a scope: destination".into());
    }
    Ok(())
}

pub fn validate_home(html: &str) -> Result<(), String> {
    if html.len() > MAX_HOME_BYTES || html.contains('\0') {
        return Err("Use at most 32 KiB without NUL characters".into());
    }
    let mut stack = Vec::new();
    let mut components = BTreeSet::new();
    let mut count = 0;
    let mut pieces = html.split('<');
    let mut content = pieces.next().is_some_and(|s| !s.trim().is_empty());
    for piece in pieces {
        let Some((token, text)) = piece.split_once('>') else {
            return Err("Missing > in home layout".into());
        };
        content |= !text.trim().is_empty();
        if let Some(end) = token.strip_prefix('/') {
            if stack.pop() != Some(end) {
                return Err(format!("Unexpected closing tag {end}"));
            }
            continue;
        }
        count += 1;
        if count > 512 || stack.len() >= 10 {
            return Err("Use at most 512 elements and 10 levels".into());
        }
        let single = token.ends_with('/');
        let body = token.strip_suffix('/').unwrap_or(token);
        let (tag, attrs) = body.split_once(char::is_whitespace).unwrap_or((body, ""));
        let inline = matches!(tag, "strong" | "em" | "small" | "span" | "a");
        if (!inline
            && matches!(
                stack.last(),
                Some(&("h1" | "h2" | "h3" | "p" | "strong" | "em" | "small" | "span" | "a"))
            ))
            || (tag == "a" && stack.contains(&"a"))
            || (tag == "li") != matches!(stack.last(), Some(&("ol" | "ul")))
        {
            return Err(format!("Invalid nesting for {tag}"));
        }
        check_attributes(tag, attrs)?;
        match tag {
            "hr" if single => {}
            _ if single && is_home_component(tag) && components.insert(tag) => content = true,
            "section" | "article" | "div" | "header" | "footer" | "nav" | "h1" | "h2" | "h3"
            | "p" | "ul" | "ol" | "li"
                if !single =>
            {
                stack.push(tag)
            }
            _ if inline && !single => stack.push(tag),
            _ => {
                return Err(format!(
                    "Unknown, malformed or duplicate home element {tag}"
                ));
            }
        }
    }
    if !stack.is_empty() || !content {
        return Err("Close all tags and include text or a component".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_publish_rejects_untrusted_actions_and_styles() {
        assert!(validate_home(r#"<nav style="display:flex;gap:12px;color:var(--accent);background-color:#fffFFF"><a href="scope:requests/req_1">Review</a></nav><scope-runs filter="failed"/><div><scope-clone/><scope-projection/></div>"#).is_ok());
        for html in [
            r#"<a href="scope:requests/../settings">Settings</a>"#,
            r#"<a href="https://outside.example">Read</a>"#,
            r#"<p style="background-color:url(https://outside.example)">Load</p>"#,
            r#"<div style="position:fixed">Overlay</div>"#,
            r#"<p style="color:var(--foreground, red)">Fallback</p>"#,
            r#"<scope-requests style="color:var(--accent)"/>"#,
            r#"<scope-files view="private"/>"#,
            r#"<a href="scope:code"><scope-readme/></a>"#,
            r#"<script>alert(1)</script>"#,
        ] {
            assert!(validate_home(html).is_err(), "{html}");
        }
        assert!(serde_json::from_str::<PublishHome>(r#"{"expected_version":1}"#).is_err());
    }
}
