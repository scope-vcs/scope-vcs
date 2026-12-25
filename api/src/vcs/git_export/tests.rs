use super::{fast_import::quote_path, *};
use scope_domain::git_commit::git_identity;

#[test]
fn request_refs_reject_unsafe_names() {
    assert!(valid_git_ref("refs/requests/feature/login"));
    assert!(valid_git_ref("refs/heads/scope/requests/req_1"));
    for unsafe_name in [
        "",
        "a..b",
        ".hidden",
        "x.lock",
        "a b",
        "a//b",
        "a/",
        "trailing.",
        "dot./child",
    ] {
        let git_ref = format!("{REQUEST_GIT_REF_PREFIX}{unsafe_name}");
        assert!(!valid_git_ref(&git_ref), "{git_ref}");
    }
    assert!(!valid_git_ref("heads/main"));
}

#[test]
fn paths_are_quoted_for_fast_import() {
    let path = ScopePath::parse("/dir/we\"ird\\name").unwrap();
    assert_eq!(quote_path(&path), "\"dir/we\\\"ird\\\\name\"");
}

#[test]
fn identities_use_public_handles_or_the_scope_system_identity() {
    assert_eq!(git_identity("ada"), "ada <ada@users.noreply.scopevcs.com>");
    assert_eq!(
        git_identity("a<d>a\n x"),
        "adax <adax@users.noreply.scopevcs.com>"
    );
    for system in ["", "<>", " \t"] {
        assert_eq!(git_identity(system), "Scope <noreply@scopevcs.com>");
    }
}
