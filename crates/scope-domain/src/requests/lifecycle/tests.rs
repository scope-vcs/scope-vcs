use super::*;

use crate::requests::fixtures::{agent, start_input, views_with_agent};

#[test]
fn public_contributors_can_only_start_requests_in_the_anyone_view() {
    let views = views_with_agent();
    let contributor = ViewId::public();
    assert!(
        validate_start_request_view(
            RequestActorRole::Public,
            &contributor,
            &ViewId::public(),
            &views
        )
        .is_ok()
    );
    for view in [ViewId::private(), agent()] {
        let error =
            validate_start_request_view(RequestActorRole::Public, &contributor, &view, &views)
                .unwrap_err();
        assert_eq!(error.kind, crate::error::DomainErrorKind::InvalidInput);
        assert_eq!(
            error.message,
            "public contributors can only create requests in the Public view"
        );
    }
}

#[test]
fn members_can_start_requests_in_any_view_they_read() {
    let views = views_with_agent();
    for (role, author_view, readable, unreadable) in [
        (
            RequestActorRole::Owner,
            ViewId::private(),
            vec![ViewId::public(), ViewId::private(), agent()],
            vec![],
        ),
        (
            RequestActorRole::Member,
            agent(),
            vec![ViewId::public(), agent()],
            vec![ViewId::private()],
        ),
        (
            RequestActorRole::Member,
            ViewId::public(),
            vec![ViewId::public()],
            vec![ViewId::private(), agent()],
        ),
    ] {
        for view in readable {
            assert!(
                validate_start_request_view(role, &author_view, &view, &views).is_ok(),
                "{author_view} {view}"
            );
        }
        for view in unreadable {
            let error = validate_start_request_view(role, &author_view, &view, &views).unwrap_err();
            assert_eq!(error.kind, crate::error::DomainErrorKind::InvalidInput);
        }
    }
    let error = start_request(
        StartRequestFacts::default(),
        StartRequestInput {
            author_view: agent(),
            view: ViewId::private(),
            ..start_input(RequestActorRole::Member)
        },
        &views,
    )
    .unwrap_err();
    assert_eq!(
        error.message,
        "requests in the Private view need an author who can read it"
    );
    let error = validate_start_request_view(
        RequestActorRole::Owner,
        &ViewId::private(),
        &ViewId::parse("ops").unwrap(),
        &views,
    )
    .unwrap_err();
    assert_eq!(error.message, "this repository has no ops view");
}
