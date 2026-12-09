use super::*;
use crate::db::{
    AddRequestInviteeCommand,
    test_support::{fixtures, read_budget::assert_round_trips},
};
use crate::error::PostgresErrorKind;
use scope_domain::repository::collaboration::{RepositoryMember, RepositoryMemberPermissions};

#[tokio::test]
async fn state_reads_preserve_viewer_visibility_and_bound_round_trips() {
    let store = postgres_store();
    let mut repo = store
        .repositories()
        .repository_for_tests("owner/repo")
        .await
        .unwrap()
        .unwrap();
    repo.graph.commits.push(fixtures::canonical_commit(
        "user_owner",
        0,
        "/public.txt",
        ZoneId::parse("public").unwrap(),
    ));
    for (user_id, view) in [
        ("member", ViewId::parse("private").unwrap()),
        ("restricted", ViewId::parse("public").unwrap()),
    ] {
        repo.collaboration.members.push(RepositoryMember {
            repo_id: repo.record.id.clone(),
            user_id: user_id.into(),
            permissions: RepositoryMemberPermissions::read_only(view),
            created_at_unix: 1,
            updated_at_unix: 1,
        });
    }
    repo.bump_content_version();
    store
        .repositories()
        .replace_repository_for_tests(repo.clone())
        .await
        .unwrap();
    store
        .admin()
        .seed_native_live_path_for_tests("owner/repo", "public", "/public.txt")
        .await
        .unwrap();
    start_public_request(&store).await;
    let requests = store.requests();
    requests
        .add_request_invitee(AddRequestInviteeCommand {
            request_id: "req_1".into(),
            actor_user_id: "user_public".into(),
            target_handle: "guest".into(),
            now_unix: 4,
        })
        .await
        .unwrap();
    let draft_error = requests
        .request_state_snapshot("owner", "repo", "req_1", None)
        .await
        .err()
        .unwrap();
    assert_eq!(draft_error.message, "request not found");
    crate::db::test_support::request_fixtures::submitted(
        &requests,
        scope_domain::requests::SubmitRequestInput {
            request_id: "req_1".into(),
            actor_user_id: "user_public".into(),
            event_id: "submitted".into(),
            now_unix: 5,
        },
    )
    .await;
    let expected = requests.request_for_tests("req_1").await.unwrap().unwrap();
    for viewer in [
        Some("user_owner"),
        Some("member"),
        Some("restricted"),
        Some("user_public"),
        Some("user_guest"),
        None,
    ] {
        let reads_author_record = matches!(viewer, Some("user_owner" | "member"));
        let snapshot = assert_round_trips(
            16 + usize::from(reads_author_record),
            requests.request_state_snapshot("owner", "repo", "req_1", viewer),
        )
        .await
        .unwrap();
        assert_eq!(snapshot.request, expected);
        assert_eq!(
            snapshot.author_record,
            reads_author_record.then_some(scope_domain::requests::AuthorRecord::FirstRequest)
        );
        assert_eq!(snapshot.is_invitee, viewer == Some("user_guest"));
        assert_eq!(snapshot.invitees[0].user.id, "user_guest");
        assert_eq!(
            snapshot.repository.access,
            viewer
                .map(|id| repo.access_for_user_id(id))
                .unwrap_or_else(
                    || scope_domain::repository::access::RepositoryAccess::anonymous(
                        repo.repo_config.views()
                    )
                )
        );
        assert_eq!(snapshot.viewer_user_id.as_deref(), viewer);
        assert_eq!(
            snapshot.revision,
            requests.latest_request_revision("req_1").await.unwrap()
        );
        assert!(snapshot.evaluation.is_none());
        assert!(snapshot.auto_merge.is_none());
        assert!(snapshot.github_connection.is_none());
    }
    for (owner, name, id, message) in [
        ("missing", "repo", "req_1", "repo not found"),
        ("owner", "repo", "missing", "request not found"),
    ] {
        let error = requests
            .request_state_snapshot(owner, name, id, Some("user_owner"))
            .await
            .err()
            .unwrap();
        assert_eq!(error.kind, PostgresErrorKind::NotFound);
        assert_eq!(error.message, message);
    }
    let mut private = public_start_input();
    private.id = "req_private".into();
    private.name = "private".into();
    private.author_user_id = "user_owner".into();
    private.author_role = RequestActorRole::Owner;
    private.author_view = ViewId::parse("private").unwrap();
    private.view = ViewId::parse("private").unwrap();
    private.event_id = "private_started".into();
    requests.start_request(private).await.unwrap();
    for viewer in [
        Some("user_owner"),
        Some("member"),
        Some("restricted"),
        Some("user_guest"),
        None,
    ] {
        let result = requests
            .request_state_snapshot("owner", "repo", "req_private", viewer)
            .await;
        if matches!(viewer, Some("user_owner" | "member")) {
            assert_eq!(result.unwrap().request.id, "req_private");
        } else {
            let error = result.err().unwrap();
            assert_eq!(error.kind, PostgresErrorKind::NotFound);
            assert_eq!(error.message, "request not found");
        }
    }
    for (author_view, record) in [
        (
            ViewId::parse("public").unwrap(),
            Some(scope_domain::requests::AuthorRecord::FirstRequest),
        ),
        (ViewId::parse("private").unwrap(), None),
    ] {
        use sea_orm::{ActiveModelTrait, EntityTrait, IntoActiveModel};
        crate::db::entities::repository_member::Entity::delete_by_id((
            repo.record.id.clone(),
            "user_public".to_string(),
        ))
        .exec(requests.db.as_ref())
        .await
        .unwrap();
        crate::db::entities::repository_member::Model::from_domain(&RepositoryMember {
            repo_id: repo.record.id.clone(),
            user_id: "user_public".into(),
            permissions: RepositoryMemberPermissions::read_only(author_view.clone()),
            created_at_unix: 6,
            updated_at_unix: 6,
        })
        .unwrap()
        .into_active_model()
        .insert(requests.db.as_ref())
        .await
        .unwrap();
        let snapshot = requests
            .request_state_snapshot("owner", "repo", "req_1", Some("user_owner"))
            .await
            .unwrap();
        assert_eq!(
            snapshot.author_record, record,
            "an author assigned the {author_view} view"
        );
    }
}
