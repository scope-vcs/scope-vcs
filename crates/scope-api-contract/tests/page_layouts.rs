use scope_api_contract::{RequestPresentation, validate_home, validate_request_presentation};
use serde::Deserialize;

#[derive(Deserialize)]
struct Case {
    name: String,
    accept: bool,
    #[serde(rename = "controls")]
    _controls: Option<Vec<String>>,
    #[serde(flatten)]
    layout: Layout,
}

#[derive(Deserialize)]
#[serde(tag = "page", rename_all = "lowercase")]
enum Layout {
    Home { html: String },
    Request(RequestPresentation),
}

#[test]
fn published_layouts_agree_with_browser_previews() -> Result<(), serde_json::Error> {
    let cases: Vec<Case> = serde_json::from_str(include_str!("page-layouts.json"))?;
    for case in cases {
        let result = match case.layout {
            Layout::Home { html } => validate_home(&html),
            Layout::Request(input) => validate_request_presentation(&input).map(drop),
        };
        assert_eq!(result.is_ok(), case.accept, "{}: {result:?}", case.name);
    }
    Ok(())
}
