use super::*;

#[test]
fn a_request_search_reads_handles_and_numbers_as_asks_or_github_issues() {
    let search = |text: Option<&str>, ask_number, github_issue_number| {
        Some(RequestSearch {
            text: text.map(str::to_string),
            ask_number,
            github_issue_number,
        })
    };
    for (input, expected) in [
        ("", None),
        ("  ", None),
        (" login  ", search(Some("login"), None, None)),
        ("142", search(Some("142"), Some(142), Some(142))),
        ("#142", search(None, Some(142), Some(142))),
        ("r-42", search(None, Some(42), None)),
        ("gh-142", search(None, None, Some(142))),
        ("r-0", search(Some("r-0"), None, None)),
        ("#0", search(Some("#0"), None, None)),
        ("#login", search(Some("#login"), None, None)),
        ("+142", search(Some("+142"), None, None)),
    ] {
        assert_eq!(RequestSearch::parse(input), expected, "{input:?}");
    }
}
