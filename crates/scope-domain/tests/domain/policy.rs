use scope_domain::policy::{ScopePath, ScopePathError};

fn path(value: &str) -> ScopePath {
    ScopePath::parse(value).unwrap()
}

#[test]
fn scope_paths_preserve_filename_whitespace_without_relaxing_absolute_paths() {
    for value in ["/ leading.txt", "/trailing.txt ", "/tab\t", "/line\n"] {
        assert_eq!(path(value).as_str(), value);
    }
    assert_eq!(
        ScopePath::parse(" /file"),
        Err(ScopePathError::RelativePath)
    );
    assert_eq!(
        ScopePath::parse("/../file"),
        Err(ScopePathError::InvalidSegment)
    );
    assert_eq!(
        ScopePath::parse("/./file"),
        Err(ScopePathError::InvalidSegment)
    );
    assert_eq!(path("//docs///file").as_str(), "/docs/file");
}
