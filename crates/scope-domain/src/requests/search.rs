use super::{
    GITHUB_ISSUE_REQUEST_NAME_PREFIX, NATIVE_ASK_REQUEST_NAME_PREFIX, ask::positive_decimal,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestSearch {
    pub text: Option<String>,
    pub ask_number: Option<u64>,
    pub github_issue_number: Option<u64>,
}

impl RequestSearch {
    pub fn parse(value: &str) -> Option<Self> {
        let value = value.trim();
        if value.is_empty() {
            return None;
        }
        let numbered = |ask_number, github_issue_number| {
            Some(Self {
                text: None,
                ask_number,
                github_issue_number,
            })
        };
        if let Some(number) = value
            .strip_prefix(NATIVE_ASK_REQUEST_NAME_PREFIX)
            .and_then(positive_decimal)
        {
            return numbered(Some(number), None);
        }
        if let Some(number) = value
            .strip_prefix(GITHUB_ISSUE_REQUEST_NAME_PREFIX)
            .and_then(positive_decimal)
        {
            return numbered(None, Some(number));
        }
        if let Some(number) = value.strip_prefix('#').and_then(positive_decimal) {
            return numbered(Some(number), Some(number));
        }
        let number = positive_decimal(value);
        Some(Self {
            text: Some(value.to_string()),
            ask_number: number,
            github_issue_number: number,
        })
    }
}

#[cfg(test)]
mod tests;
