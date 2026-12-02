use crate::support::{OWNER, member, outsider, owner};
use scope_domain::{
    error::DomainErrorKind,
    github::connection::{
        ConnectGitHubRepository, GITHUB_REQUIRED_CHECKS_LIMIT, GitHubConnection,
        GitHubConnectionStatus, GitHubDisconnectReason, GitHubInstallationChange,
        GitHubRepositoryVisibility, MAIN_PUBLICATION_OFF_MESSAGE, MAIN_WITHHELD_MESSAGE,
        acknowledge_public_github_repository, connect_github_repository,
        disconnect_github_repository, set_github_main_publication, set_github_required_checks,
    },
    repository::{
        RepoLifecycleState,
        access::{RepositoryAccess, repository_access_for_user_id},
        collaboration::RepositoryMemberPermissions,
    },
    requests::GitHubPushDestination,
    views::Views,
};
use std::collections::BTreeSet;

const NOW: u64 = 1_000;

fn command(repository_id: &str, github_repository_id: u64) -> ConnectGitHubRepository {
    ConnectGitHubRepository {
        repository_id: repository_id.to_string(),
        installation_id: 7,
        github_repository_id,
        github_full_name: format!("octo/repo-{github_repository_id}"),
        github_private: true,
        acknowledge_public: false,
        run_import_count: 50,
        user_id: OWNER.to_string(),
        now_unix: NOW,
    }
}

fn connected(repository_id: &str, github_repository_id: u64) -> GitHubConnection {
    connect_github_repository(
        owner(),
        None,
        None,
        command(repository_id, github_repository_id),
    )
    .unwrap()
}

#[test]
fn maintainers_connect_and_disconnect_but_others_cannot() {
    let link = connect_github_repository(member(), None, None, command("owner/repo", 42)).unwrap();
    assert_eq!(link.status, GitHubConnectionStatus::Connected);
    assert_eq!(link.github_full_name, "octo/repo-42");
    assert_eq!(link.connected_by.as_deref(), Some(OWNER));

    let denied = connect_github_repository(outsider(), None, None, command("owner/repo", 42));
    assert_eq!(denied.unwrap_err().kind, DomainErrorKind::Forbidden);
    assert_eq!(
        disconnect_github_repository(outsider(), Some(&link))
            .unwrap_err()
            .kind,
        DomainErrorKind::Forbidden
    );
    disconnect_github_repository(member(), Some(&link)).unwrap();
    assert_eq!(
        disconnect_github_repository(owner(), None)
            .unwrap_err()
            .kind,
        DomainErrorKind::NotFound
    );
}

#[test]
fn a_github_repository_serves_one_scope_repository_at_a_time() {
    let elsewhere = connected("owner/other", 42);
    let error =
        connect_github_repository(owner(), None, Some(&elsewhere), command("owner/repo", 42))
            .unwrap_err();
    assert_eq!(error.kind, DomainErrorKind::Conflict);
    assert_eq!(
        error.message,
        "octo/repo-42 is already connected to another Scope repository."
    );

    let mut uninstalled = elsewhere;
    assert!(uninstalled.apply_installation_change(7, &GitHubInstallationChange::Uninstalled, NOW));
    connect_github_repository(owner(), None, Some(&uninstalled), command("owner/repo", 42))
        .unwrap();
}

#[test]
fn a_connected_repository_must_disconnect_before_linking_another() {
    let current = connected("owner/repo", 42);
    let error = connect_github_repository(owner(), Some(&current), None, command("owner/repo", 43))
        .unwrap_err();
    assert_eq!(error.kind, DomainErrorKind::Conflict);

    let mut moved = command("owner/repo", 42);
    moved.installation_id = 8;
    let refreshed =
        connect_github_repository(owner(), Some(&current), Some(&current), moved).unwrap();
    assert_eq!(refreshed.installation_id, 8);
}

#[test]
fn a_disconnected_link_reconnects() {
    let mut current = connected("owner/repo", 42);
    assert!(current.apply_installation_change(7, &GitHubInstallationChange::Suspended, NOW));
    let reconnected =
        connect_github_repository(owner(), Some(&current), None, command("owner/repo", 43))
            .unwrap();
    assert_eq!(reconnected.status, GitHubConnectionStatus::Connected);
    assert_eq!(reconnected.github_repository_id, 43);
}

#[test]
fn malformed_github_repositories_are_rejected() {
    for name in [
        "",
        "octo",
        "octo/",
        "/repo",
        "octo/re po",
        "octo/repo/extra",
    ] {
        let mut bad = command("owner/repo", 42);
        bad.github_full_name = name.to_string();
        assert_eq!(
            connect_github_repository(owner(), None, None, bad)
                .unwrap_err()
                .kind,
            DomainErrorKind::InvalidInput,
            "{name:?}"
        );
    }
    let mut zero = command("owner/repo", 42);
    zero.installation_id = 0;
    assert!(connect_github_repository(owner(), None, None, zero).is_err());
}

#[test]
fn installation_changes_disconnect_only_affected_links() {
    let cases = [
        (
            GitHubInstallationChange::Uninstalled,
            GitHubDisconnectReason::AppUninstalled,
        ),
        (
            GitHubInstallationChange::Suspended,
            GitHubDisconnectReason::InstallationSuspended,
        ),
        (
            GitHubInstallationChange::RepositoriesRemoved(BTreeSet::from([41, 42])),
            GitHubDisconnectReason::RepositoryRemoved,
        ),
    ];
    for (change, reason) in cases {
        let mut link = connected("owner/repo", 42);
        assert!(link.apply_installation_change(7, &change, NOW + 5));
        assert_eq!(
            link.status,
            GitHubConnectionStatus::Disconnected {
                reason,
                at_unix: NOW + 5
            }
        );
        assert!(!link.apply_installation_change(7, &change, NOW + 6));
    }

    let mut link = connected("owner/repo", 42);
    assert!(!link.apply_installation_change(8, &GitHubInstallationChange::Uninstalled, NOW));
    assert!(!link.apply_installation_change(
        7,
        &GitHubInstallationChange::RepositoriesRemoved(BTreeSet::from([43])),
        NOW
    ));
    assert!(link.is_connected());
}

#[test]
fn maintainers_name_required_checks_once_each_in_their_order() {
    let names = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
    assert_eq!(
        set_github_required_checks(member(), names(&[" ci / test ", "lint", "ci / test"])).unwrap(),
        ["ci / test", "lint"]
    );
    assert_eq!(
        set_github_required_checks(owner(), Vec::new()).unwrap(),
        Vec::<String>::new()
    );
    assert_eq!(
        set_github_required_checks(outsider(), names(&["ci"]))
            .unwrap_err()
            .kind,
        DomainErrorKind::Forbidden
    );
    for invalid in [
        names(&["  "]),
        vec!["x".repeat(256)],
        (0..=GITHUB_REQUIRED_CHECKS_LIMIT)
            .map(|index| format!("check {index}"))
            .collect(),
    ] {
        assert_eq!(
            set_github_required_checks(owner(), invalid)
                .unwrap_err()
                .kind,
            DomainErrorKind::InvalidInput
        );
    }
}

fn publisher() -> RepositoryAccess {
    repository_access_for_user_id(
        OWNER,
        RepoLifecycleState::Ready,
        Some(RepositoryMemberPermissions {
            can_change_file_visibility: true,
            ..RepositoryMemberPermissions::read_only(crate::support::private())
        }),
        "user_publisher",
        &scope_domain::views::Views::builtin(),
    )
}

#[test]
fn only_a_maintainer_who_can_change_file_visibility_connects_a_public_repository_knowingly() {
    let public = |acknowledge_public| ConnectGitHubRepository {
        github_private: false,
        acknowledge_public,
        ..command("owner/repo", 42)
    };
    assert_eq!(
        connect_github_repository(owner(), None, None, public(false))
            .unwrap_err()
            .kind,
        DomainErrorKind::Conflict
    );
    assert_eq!(
        connect_github_repository(member(), None, None, public(true))
            .unwrap_err()
            .kind,
        DomainErrorKind::Forbidden
    );
    for access in [owner(), publisher()] {
        let link = connect_github_repository(access, None, None, public(true)).unwrap();
        assert_eq!(
            link.visibility,
            GitHubRepositoryVisibility::Public { acknowledged: true }
        );
        assert!(link.may_receive_private_requests());
    }
    assert_eq!(
        connect_github_repository(member(), None, None, command("owner/repo", 42))
            .unwrap()
            .visibility,
        GitHubRepositoryVisibility::Private
    );
}

#[test]
fn a_repository_that_becomes_public_receives_no_private_request_until_confirmed() {
    let mut link = connected("owner/repo", 42);
    assert!(!link.apply_visibility(true));
    assert!(link.apply_visibility(false));
    assert_eq!(
        link.visibility,
        GitHubRepositoryVisibility::Public {
            acknowledged: false
        }
    );
    assert!(!link.may_receive_private_requests());
    assert!(!link.apply_visibility(false));

    assert_eq!(
        acknowledge_public_github_repository(member(), Some(&link))
            .unwrap_err()
            .kind,
        DomainErrorKind::Forbidden
    );
    let confirmed = acknowledge_public_github_repository(publisher(), Some(&link)).unwrap();
    assert!(confirmed.may_receive_private_requests());

    let mut link = confirmed;
    assert!(link.apply_visibility(true));
    assert!(link.apply_visibility(false));
    assert!(!link.may_receive_private_requests());
    assert_eq!(
        acknowledge_public_github_repository(owner(), Some(&connected("owner/repo", 42)))
            .unwrap_err()
            .kind,
        DomainErrorKind::Conflict
    );
}

#[test]
fn only_a_full_view_maintainer_who_may_publish_turns_on_main_publication() {
    let views = Views::builtin();
    let link = connected("owner/repo", 42);
    assert!(!link.publishes_main);
    let public_view_publisher = RepositoryAccess {
        view: Some(crate::support::public()),
        ..publisher()
    };
    for (access, kind) in [
        (outsider(), DomainErrorKind::Forbidden),
        (member(), DomainErrorKind::Forbidden),
        (public_view_publisher, DomainErrorKind::Forbidden),
    ] {
        assert_eq!(
            set_github_main_publication(&access, &views, Some(&link), true)
                .unwrap_err()
                .kind,
            kind
        );
    }
    for access in [owner(), publisher()] {
        let enabled = set_github_main_publication(&access, &views, Some(&link), true).unwrap();
        assert!(enabled.publishes_main);
        assert_eq!(enabled.main_publication_refusal(), None);
    }
    let enabled = set_github_main_publication(&owner(), &views, Some(&link), true).unwrap();
    let disabled = set_github_main_publication(&member(), &views, Some(&enabled), false).unwrap();
    assert!(!disabled.publishes_main);
    assert_eq!(
        disabled.main_publication_refusal(),
        Some(MAIN_PUBLICATION_OFF_MESSAGE)
    );
    assert_eq!(
        set_github_main_publication(&owner(), &views, None, true)
            .unwrap_err()
            .kind,
        DomainErrorKind::NotFound
    );
}

#[test]
fn main_is_published_only_to_a_private_or_confirmed_public_github_repository() {
    let views = Views::builtin();
    let mut link = connected("owner/repo", 42);
    assert!(link.apply_visibility(false));
    let refused = set_github_main_publication(&owner(), &views, Some(&link), true).unwrap_err();
    assert_eq!(refused.kind, DomainErrorKind::Conflict);
    assert_eq!(refused.message, MAIN_WITHHELD_MESSAGE);

    let confirmed = acknowledge_public_github_repository(owner(), Some(&link)).unwrap();
    let mut enabled =
        set_github_main_publication(&owner(), &views, Some(&confirmed), true).unwrap();
    assert_eq!(enabled.main_publication_refusal(), None);
    assert!(enabled.apply_visibility(true));
    assert!(enabled.publishes_main);
    assert!(enabled.apply_visibility(false));
    assert!(!enabled.publishes_main);
    assert_eq!(
        enabled.main_publication_refusal(),
        Some(MAIN_WITHHELD_MESSAGE)
    );
    let reconfirmed = acknowledge_public_github_repository(publisher(), Some(&enabled)).unwrap();
    assert_eq!(
        reconfirmed.main_publication_refusal(),
        Some(MAIN_PUBLICATION_OFF_MESSAGE)
    );
}

#[test]
fn main_publication_follows_the_connection_and_ends_when_it_does() {
    let views = Views::builtin();
    let link = connected("owner/repo", 42);
    assert_eq!(GitHubPushDestination::for_main_publication(&link), None);
    let mut enabled = set_github_main_publication(&owner(), &views, Some(&link), true).unwrap();
    assert_eq!(
        GitHubPushDestination::for_main_publication(&enabled),
        Some(GitHubPushDestination::of(&enabled))
    );
    assert!(enabled.apply_installation_change(7, &GitHubInstallationChange::Suspended, NOW));
    assert!(!enabled.publishes_main);
    assert_eq!(GitHubPushDestination::for_main_publication(&enabled), None);
    assert_eq!(
        set_github_main_publication(&owner(), &views, Some(&enabled), true)
            .unwrap_err()
            .kind,
        DomainErrorKind::NotFound
    );
    let reconnected =
        connect_github_repository(owner(), Some(&enabled), None, command("owner/repo", 42))
            .unwrap();
    assert!(!reconnected.publishes_main);
}
