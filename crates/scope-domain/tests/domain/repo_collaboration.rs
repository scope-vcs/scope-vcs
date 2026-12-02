use scope_domain::{
    account::UserAccount,
    error::DomainErrorKind,
    repo_collaboration::{
        AcceptRepositoryInviteOutcome, CreateRepositoryInviteCommand,
        REPOSITORY_INVITE_RETENTION_SECS, REPOSITORY_INVITE_TTL_SECS,
        RepositoryInviteLanding::{self, AccessRemoved, Expired, Member, Open, Revoked, Used},
        RepositoryInviteViewer::{EmailUnverified, Ready, SignedOut, WrongAccount},
        accept_repository_invite, create_repository_invite, issue_repository_invite_link,
        prune_ended_repository_invites, remove_repository_member, repository_invite_landing,
        revoke_repository_invite,
    },
    repository::{
        RepoLifecycleState::Ready as RepoReady,
        Repository,
        collaboration::{
            CollaborationState, RepositoryInvite, RepositoryInviteState, RepositoryMember,
            RepositoryMemberPermissions,
        },
    },
    views::{ViewDefinition, ViewId, ViewIncludes, ViewReaders, Views},
};

const OWNER_ID: &str = "user_owner";
const INVITE_ID: &str = "invite";
const FIRST_LINK: &str = "sha256:first";
const CREATED_AT: u64 = 1_000;
const EXPIRES_AT: u64 = CREATED_AT + REPOSITORY_INVITE_TTL_SECS;

fn user(id: &str, email: &str) -> UserAccount {
    UserAccount {
        id: id.to_string(),
        handle: id.to_string(),
        email: email.to_string(),
        email_verified: true,
    }
}

fn owner() -> UserAccount {
    user(OWNER_ID, "owner@example.com")
}

fn invitee() -> UserAccount {
    user("user_invitee", "Invitee@Example.com")
}

fn invite(repo: &mut CollaborationState, link_hash: &str, now_unix: u64) -> Result<(), String> {
    let id = format!("{INVITE_ID}{now_unix}");
    create_repository_invite(
        repo,
        CreateRepositoryInviteCommand {
            id: id.clone(),
            owner: &owner(),
            invited_email: " invitee@example.com ".to_string(),
            invitee: None,
            permissions: RepositoryMemberPermissions::read_only(crate::support::private()),
            now_unix,
        },
    )
    .map_err(|error| error.to_string())?;
    issue_repository_invite_link(repo, OWNER_ID, &id, link_hash.to_string(), now_unix)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

fn repo_with_invite() -> CollaborationState {
    let created =
        Repository::new(&owner(), "repo", crate::support::private(), "repoi_test").unwrap();
    let mut repo = CollaborationState {
        record: created.record,
        views: created.repo_config.views,
        collaboration: created.collaboration,
    };
    repo.record.lifecycle_state = RepoReady;
    invite(&mut repo, FIRST_LINK, CREATED_AT).unwrap();
    repo
}

fn collaboration(repo: &CollaborationState) -> (Vec<RepositoryInvite>, Vec<RepositoryMember>, u64) {
    (
        repo.collaboration.invitations.clone(),
        repo.collaboration.members.clone(),
        repo.record.change_version,
    )
}

fn invite_id() -> String {
    format!("{INVITE_ID}{CREATED_AT}")
}

fn landing(
    repo: &CollaborationState,
    viewer: Option<&UserAccount>,
    now_unix: u64,
) -> RepositoryInviteLanding {
    repository_invite_landing(repo, &repo.collaboration.invitations[0], viewer, now_unix)
}

fn accept_error(
    repo: &mut CollaborationState,
    user: &UserAccount,
    link: &str,
    now_unix: u64,
) -> String {
    match accept_repository_invite(repo, user, link, now_unix) {
        Ok(_) => panic!("acceptance should be refused"),
        Err(error) => error.to_string(),
    }
}

#[test]
fn an_open_invite_tells_each_viewer_what_stands_between_them_and_accepting() {
    let repo = repo_with_invite();
    let mut unverified = invitee();
    unverified.email_verified = false;

    assert_eq!(landing(&repo, None, CREATED_AT), Open(SignedOut));
    assert_eq!(
        landing(
            &repo,
            Some(&user("user_other", "other@example.com")),
            CREATED_AT
        ),
        Open(WrongAccount)
    );
    assert_eq!(
        landing(&repo, Some(&unverified), CREATED_AT),
        Open(EmailUnverified)
    );
    assert_eq!(landing(&repo, Some(&invitee()), CREATED_AT), Open(Ready));
    assert_eq!(landing(&repo, Some(&owner()), CREATED_AT), Member);
}

#[test]
fn only_the_verified_invited_account_can_accept() {
    let mut repo = repo_with_invite();
    let mut unverified = invitee();
    unverified.email_verified = false;
    let before = collaboration(&repo);

    for viewer in [unverified, user("user_other", "other@example.com")] {
        assert!(accept_error(&mut repo, &viewer, FIRST_LINK, CREATED_AT).contains("verified"));
    }
    assert!(
        accept_error(&mut repo, &invitee(), "sha256:unknown", CREATED_AT).contains("not found")
    );
    assert_eq!(collaboration(&repo), before);
}

#[test]
fn a_repeated_acceptance_returns_the_same_membership_without_changing_anything() {
    let mut repo = repo_with_invite();
    let AcceptRepositoryInviteOutcome::Accepted(member) =
        accept_repository_invite(&mut repo, &invitee(), FIRST_LINK, CREATED_AT + 5).unwrap()
    else {
        panic!("first acceptance should create the membership");
    };
    let accepted = collaboration(&repo);

    let AcceptRepositoryInviteOutcome::AlreadyAccepted(repeated) =
        accept_repository_invite(&mut repo, &invitee(), FIRST_LINK, CREATED_AT + 9).unwrap()
    else {
        panic!("repeat acceptance should report the existing membership");
    };

    assert_eq!(repeated, member);
    assert_eq!(collaboration(&repo), accepted);
    assert_eq!(landing(&repo, Some(&invitee()), CREATED_AT + 9), Member);
    assert_eq!(landing(&repo, Some(&owner()), CREATED_AT + 9), Member);
    assert_eq!(landing(&repo, None, CREATED_AT + 9), Used);
    let other = user("user_other", "other@example.com");
    assert_eq!(landing(&repo, Some(&other), CREATED_AT + 9), Used);
    assert!(accept_error(&mut repo, &other, FIRST_LINK, CREATED_AT + 9).contains("already used"));
}

#[test]
fn a_removed_member_cannot_replay_the_invite() {
    let mut repo = repo_with_invite();
    accept_repository_invite(&mut repo, &invitee(), FIRST_LINK, CREATED_AT).unwrap();
    remove_repository_member(&mut repo, OWNER_ID, &invitee().id).unwrap();

    assert_eq!(landing(&repo, Some(&invitee()), CREATED_AT), AccessRemoved);
    assert!(accept_error(&mut repo, &invitee(), FIRST_LINK, CREATED_AT).contains("removed"));
    assert!(repo.collaboration.members.is_empty());
}

#[test]
fn a_new_link_leaves_earlier_links_and_the_expiry_alone() {
    let mut repo = repo_with_invite();

    let issued = issue_repository_invite_link(
        &mut repo,
        OWNER_ID,
        &invite_id(),
        "sha256:second".to_string(),
        CREATED_AT + 60,
    )
    .unwrap();

    assert_eq!(issued.link_hashes, [FIRST_LINK, "sha256:second"]);
    assert_eq!(issued.expires_at_unix, EXPIRES_AT);
    assert!(
        issue_repository_invite_link(
            &mut repo,
            "user_invitee",
            &invite_id(),
            "sha256:third".to_string(),
            CREATED_AT + 60,
        )
        .is_err()
    );
    accept_repository_invite(&mut repo, &invitee(), FIRST_LINK, CREATED_AT + 61).unwrap();
}

#[test]
fn revoking_stops_every_link_and_wins_over_a_later_acceptance() {
    let mut repo = repo_with_invite();
    issue_repository_invite_link(
        &mut repo,
        OWNER_ID,
        &invite_id(),
        "sha256:second".to_string(),
        CREATED_AT,
    )
    .unwrap();
    revoke_repository_invite(&mut repo, OWNER_ID, &invite_id(), CREATED_AT + 1).unwrap();

    assert_eq!(landing(&repo, Some(&invitee()), CREATED_AT + 2), Revoked);
    for link in [FIRST_LINK, "sha256:second"] {
        assert!(accept_error(&mut repo, &invitee(), link, CREATED_AT + 2).contains("revoked"));
    }
    assert!(revoke_repository_invite(&mut repo, OWNER_ID, &invite_id(), CREATED_AT + 3).is_err());
    assert!(
        issue_repository_invite_link(
            &mut repo,
            OWNER_ID,
            &invite_id(),
            "sha256:third".to_string(),
            CREATED_AT + 3,
        )
        .is_err()
    );
}

#[test]
fn expiry_follows_the_clock_and_frees_the_email_for_a_new_invite() {
    let mut repo = repo_with_invite();
    let stored = collaboration(&repo);

    assert_eq!(
        repo.collaboration.invitations[0].state(EXPIRES_AT - 1),
        RepositoryInviteState::Pending
    );
    assert!(
        invite(&mut repo, "sha256:duplicate", EXPIRES_AT - 1)
            .unwrap_err()
            .contains("pending")
    );
    assert_eq!(
        repo.collaboration.invitations[0].state(EXPIRES_AT),
        RepositoryInviteState::Expired
    );
    assert_eq!(landing(&repo, Some(&invitee()), EXPIRES_AT), Expired);
    assert!(accept_error(&mut repo, &invitee(), FIRST_LINK, EXPIRES_AT).contains("expired"));
    assert_eq!(collaboration(&repo), stored);

    invite(&mut repo, "sha256:renewed", EXPIRES_AT).unwrap();
    assert!(accept_error(&mut repo, &invitee(), FIRST_LINK, EXPIRES_AT).contains("expired"));
    accept_repository_invite(&mut repo, &invitee(), "sha256:renewed", EXPIRES_AT).unwrap();
}

#[test]
fn an_invite_is_pruned_once_it_has_been_over_for_the_retention_period() {
    let mut repo = repo_with_invite();
    let accepted_at = CREATED_AT + 5;
    accept_repository_invite(&mut repo, &invitee(), FIRST_LINK, accepted_at).unwrap();
    let kept = collaboration(&repo);

    let pruned_at = accepted_at + REPOSITORY_INVITE_RETENTION_SECS;
    assert!(prune_ended_repository_invites(&mut repo, pruned_at - 1).is_empty());
    assert_eq!(collaboration(&repo), kept);

    let pruned = prune_ended_repository_invites(&mut repo, pruned_at);
    assert_eq!(pruned.len(), 1);
    assert!(repo.collaboration.invitations.is_empty());
    assert_eq!(repo.collaboration.members, kept.1);
    assert_eq!(repo.record.change_version, kept.2 + 1);
}

#[test]
fn invites_name_an_existing_view_and_relabellers_need_the_full_view() {
    let mut repo = repo_with_invite();
    let mut invite = |view: &str, can_push: bool, can_change_file_visibility: bool| {
        create_repository_invite(
            &mut repo,
            CreateRepositoryInviteCommand {
                id: invite_id(),
                owner: &owner(),
                invited_email: "other@example.com".to_string(),
                invitee: None,
                permissions: RepositoryMemberPermissions {
                    view: ViewId::parse(view).unwrap(),
                    can_push,
                    can_change_file_visibility,
                },
                now_unix: CREATED_AT,
            },
        )
    };
    for (view, can_push, can_change_file_visibility) in
        [("agent", false, false), ("public", false, true)]
    {
        assert_eq!(
            invite(view, can_push, can_change_file_visibility)
                .unwrap_err()
                .kind,
            DomainErrorKind::InvalidInput
        );
    }
    assert!(invite("public", true, false).is_ok());
    assert!(
        Repository::new(
            &owner(),
            "other",
            ViewId::parse("agent").unwrap(),
            "repoi_other"
        )
        .is_err()
    );
}

#[test]
fn invites_to_a_custom_view_accept_only_while_the_view_exists() {
    let mut repo = repo_with_invite();
    let agent = ViewDefinition {
        id: ViewId::parse("agent").unwrap(),
        name: "Agent".into(),
        includes: ViewIncludes::Some([crate::support::public()].into()),
        readers: ViewReaders::Assigned,
    };
    let mut definitions: Vec<ViewDefinition> = Views::builtin().into();
    definitions.push(agent.clone());
    repo.views = Views::new(definitions).unwrap();
    let id = invite_id();
    create_repository_invite(
        &mut repo,
        CreateRepositoryInviteCommand {
            id: id.clone(),
            owner: &owner(),
            invited_email: "agent@example.com".to_string(),
            invitee: None,
            permissions: RepositoryMemberPermissions {
                view: agent.id.clone(),
                ..RepositoryMemberPermissions::read_only(crate::support::private())
            },
            now_unix: CREATED_AT,
        },
    )
    .unwrap();
    issue_repository_invite_link(&mut repo, OWNER_ID, &id, "sha256:agent".into(), CREATED_AT)
        .unwrap();
    let agent_user = UserAccount {
        email: "agent@example.com".to_string(),
        ..invitee()
    };

    repo.views = Views::builtin();
    let Err(refused) =
        accept_repository_invite(&mut repo, &agent_user, "sha256:agent", CREATED_AT + 1)
    else {
        panic!("a removed view must refuse the invite");
    };
    assert_eq!(refused.kind, DomainErrorKind::Conflict);
    assert!(repo.member_for_user(&agent_user.id).is_none());

    let mut definitions: Vec<ViewDefinition> = Views::builtin().into();
    definitions.push(agent.clone());
    repo.views = Views::new(definitions).unwrap();
    match accept_repository_invite(&mut repo, &agent_user, "sha256:agent", CREATED_AT + 2).unwrap()
    {
        AcceptRepositoryInviteOutcome::Accepted(member) => {
            assert_eq!(member.permissions.view, agent.id);
        }
        AcceptRepositoryInviteOutcome::AlreadyAccepted(_) => panic!("invite was new"),
    }
}
