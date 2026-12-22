use std::collections::{BTreeMap, BTreeSet};

contract_types! {
    #[serde(deny_unknown_fields)]
    pub struct RequestPresentation {
        pub html: String,
        #[serde(default)]
        pub demos: BTreeMap<String, String>,
    }

    pub struct RequestPresentationResponse {
        pub version: u64,
        pub revision_id: Option<String>,
        pub presentation: Option<RequestPresentation>,
    }

    #[serde(deny_unknown_fields)]
    pub struct PublishRequestPresentation {
        pub expected_version: u64,
        #[serde(deserialize_with = "serde::Deserialize::deserialize")]
        pub expected_revision_id: Option<String>,
        #[serde(deserialize_with = "serde::Deserialize::deserialize")]
        pub presentation: Option<RequestPresentation>,
    }
}

pub const MAX_PRESENTATION_HTML_BYTES: usize = 32 * 1024;
pub const MAX_PRESENTATION_DEMOS: usize = 4;
pub const MAX_PRESENTATION_DEMO_BYTES: usize = 256 * 1024;

pub const REQUEST_PRESENTATION_GUIDE: &str = r#"Supply html (index.html) and demos (name to standalone HTML document, name.html on disk).
Choose what helps a reviewer decide. Keep the request's Markdown description useful as a fallback.
Before submitting, preview the rendered request page and refine the layout to fit the repository’s style and the changes under review.
Layout uses literal text and these paired tags:
section article main div header footer h1 h2 h3 p small strong em ul ol li
On paired tags the only optional attribute is style="color:var(--accent);background-color:var(--surface)". Use either or both properties with var(--foreground), var(--background), var(--surface), var(--accent), var(--muted-foreground) or var(--border). The accent token uses accent ink for text and a soft fill for backgrounds. Containers enclosing native components, media or demos ignore both colors so controls stay legible.
Use <hr/> for a divider. A header or footer places controls in a row.
Optional native components, once each, outside text tags:
<scope-title/> <scope-author/> <scope-status/> <scope-checks/> <scope-merge/>
<scope-changes/> <scope-description/> <scope-feedback/> <scope-discussion/>
<scope-clone/> <scope-projection/> (shared with repository homes: the reader's clone command and an animated repository projection)
Place a demo with <scope-demo name="example"/> and supply example.html.
Use lowercase names (a-z, 0-9, hyphen, underscore), 1-48 characters.
Demos run separately with inline CSS and JavaScript. Use sample data only. No network, accounts, forms, or privileges. Never collect credentials or imitate review controls.
In demo CSS use var(--foreground), var(--background), var(--surface), var(--muted-foreground), var(--border) and var(--success). Use var(--theme-accent) for accent text and var(--accent) for soft fills. Fit narrow and wide screens, support both themes, keyboard and reduced motion.
Place a photo or video with <scope-media id="attachment_ID"/>. Attach it to the request description first and copy the ID from its /request-attachments/ link. It needs to stay there so Standard view shows it too. The link text becomes its caption.
Use a video when timing or motion is the evidence, and a demo when the reviewer needs to try something. Videos wait for the reader to press play.
Limits: 32 KiB layout, 10 levels, 512 elements, 4 demos totaling 256 KiB.
Example:
<section><h1>Does the delivery retry?</h1><scope-demo name="example"/><footer><scope-status/><scope-merge/></footer></section>"#;

const STRUCTURE: &[&str] = &[
    "section", "article", "main", "div", "header", "footer", "ul", "ol", "li",
];
const TEXT: &[&str] = &["h1", "h2", "h3", "p", "small", "strong", "em"];
const COMPONENTS: &[&str] = &[
    "title",
    "author",
    "status",
    "checks",
    "merge",
    "changes",
    "description",
    "feedback",
    "discussion",
];

fn valid_colors(style: &str) -> bool {
    let mut keys = BTreeSet::new();
    for pair in style.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        let Some((key, value)) = pair.split_once(':') else {
            return false;
        };
        let key = key.trim();
        if !matches!(key, "color" | "background-color")
            || !keys.insert(key)
            || !crate::home::is_layout_color(value.trim())
        {
            return false;
        }
    }
    !keys.is_empty()
}

pub fn validate_request_presentation(
    input: &RequestPresentation,
) -> Result<BTreeSet<&str>, String> {
    if input.html.contains('\0') || input.demos.values().any(|s| s.contains('\0')) {
        return Err("Remove NUL characters from the presentation".into());
    }
    if input.html.len() > MAX_PRESENTATION_HTML_BYTES {
        return Err("Layout exceeds 32 KiB".into());
    }
    if input.demos.len() > MAX_PRESENTATION_DEMOS
        || input.demos.values().map(String::len).sum::<usize>() > MAX_PRESENTATION_DEMO_BYTES
    {
        return Err("Use at most four demos totaling 256 KiB".into());
    }
    let mut parents = Vec::new();
    let mut used = BTreeSet::new();
    let mut demos = BTreeSet::new();
    let mut media = BTreeSet::new();
    let mut elements = 0;
    let mut html = input.html.as_str();
    let mut content = false;
    while let Some((text, rest)) = html.split_once('<') {
        content |= !text.trim().is_empty();
        let (tag, tail) = rest.split_once('>').ok_or("Unclosed tag")?;
        html = tail;
        if let Some(end) = tag.strip_prefix('/') {
            if parents.pop() != Some(end) {
                return Err(format!("Unexpected closing tag </{end}>"));
            }
            continue;
        }
        elements += 1;
        if elements > 512 || parents.len() >= 10 {
            return Err("Use at most 512 elements and 10 levels".into());
        }
        let (name, attrs) = tag.split_once(char::is_whitespace).unwrap_or((tag, ""));
        let inline = parents.last().is_some_and(|parent| TEXT.contains(parent));
        if inline && !matches!(name, "strong" | "em" | "small") {
            return Err(format!("Move <{tag}> outside the text element"));
        }
        if name == "li" && !matches!(parents.last().copied(), Some("ul" | "ol")) {
            return Err("Place list items directly inside a list".into());
        }
        if STRUCTURE.contains(&name) || TEXT.contains(&name) {
            if name != tag
                && !attrs
                    .trim_start()
                    .strip_prefix("style=\"")
                    .and_then(|s| s.strip_suffix('"'))
                    .is_some_and(valid_colors)
            {
                return Err(format!("Invalid style or attribute on <{name}>"));
            }
            parents.push(name);
            continue;
        }
        let single = tag
            .strip_suffix('/')
            .ok_or_else(|| format!("Unsupported element <{tag}> or missing />"))?
            .trim_end();
        if single == "hr" {
            continue;
        }
        if let Some(key) = single
            .strip_prefix("scope-demo name=\"")
            .and_then(|s| s.strip_suffix('"'))
        {
            if !(1..=48).contains(&key.len())
                || !key.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-')
                })
                || input
                    .demos
                    .get(key)
                    .is_none_or(|source| source.trim().is_empty())
            {
                return Err(format!("Invalid or missing demo {key:?}"));
            }
            if !demos.insert(key) {
                return Err(format!("Duplicate demo {key}"));
            }
            content = true;
            continue;
        }
        if let Some(id) = single
            .strip_prefix("scope-media id=\"")
            .and_then(|s| s.strip_suffix('"'))
        {
            if !(1..=128).contains(&id.len())
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
            {
                return Err(format!("Invalid attachment ID {id:?}"));
            }
            if !media.insert(id) {
                return Err(format!("Duplicate media {id}"));
            }
            content = true;
            continue;
        }
        let Some(component) = single.strip_prefix("scope-").filter(|c| {
            COMPONENTS.contains(c) || crate::home::SHARED_LAYOUT_COMPONENTS.contains(c)
        }) else {
            return Err(format!("Unknown component <{tag}>"));
        };
        if !used.insert(component) {
            return Err(format!("Duplicate component <{tag}>"));
        }
        content = true;
    }
    if let Some(parent) = parents.last() {
        return Err(format!("Missing </{parent}>"));
    }
    if !content && html.trim().is_empty() {
        return Err("Provide text or a component".into());
    }
    if demos.len() != input.demos.len() {
        return Err("Remove unreferenced demos".into());
    }
    Ok(media)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_rejects_privileged_markup_and_unbound_documents() {
        let mut value = RequestPresentation {
            html: r#"<section><h1 style="color:var(--accent);background-color:var(--surface)">Try</h1><scope-demo name="try"/><footer><scope-clone/><scope-merge/></footer><scope-projection/></section>"#
                .into(),
            demos: BTreeMap::from([("try".into(), "<script>draw()</script>".into())]),
        };
        assert!(validate_request_presentation(&value).is_ok());
        for extra in [
            "<script>draw()</script>",
            "<div style=\"display:none\"></div>",
            r#"<h1 style="color:#123456">Hidden</h1>"#,
            r#"<div style="color:var(--accent);background-color:url(/log)"></div>"#,
            r#"<scope-checks style="color:var(--background)"/>"#,
            "<scope-merge/>",
            "<scope-demo name=\"missing\"/>",
            "<scope-status enabled/>",
            "</p>",
            "<ul><li>one<li>two</li></li></ul>",
        ] {
            let mut invalid = value.clone();
            invalid.html.push_str(extra);
            assert!(validate_request_presentation(&invalid).is_err());
        }
        value.html = "<scope-title/>".into();
        assert!(validate_request_presentation(&value).is_err());
    }
}
