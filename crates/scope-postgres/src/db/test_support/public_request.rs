use super::{ready_repository, test_user};
use crate::db::{CatalogFixture, MetadataStore};
use scope_domain::{
    requests::{RequestActorRole, RequestBase, StartRequestInput},
    views::ViewId,
};

pub fn public_request_catalog() -> CatalogFixture {
    let owner = test_user("user_owner", "owner");
    let repo = ready_repository(&owner, "repo", "repoi_test");
    let mut catalog = CatalogFixture::default();
    for user in [
        owner,
        test_user("user_public", "public"),
        test_user("user_guest", "guest"),
    ] {
        catalog.users.insert(user.id.clone(), user);
    }
    catalog.repositories.insert(repo.record.id.clone(), repo);
    catalog
}

pub fn public_start_input() -> StartRequestInput {
    StartRequestInput {
        id: "req_1".to_string(),
        repo_id: "owner/repo".to_string(),
        name: "fix-parser".to_string(),
        author_user_id: "user_public".to_string(),
        title: Some("Fix parser crash".to_string()),
        description_markdown: None,
        author_role: RequestActorRole::Public,
        author_view: ViewId::parse("public").unwrap(),
        view: ViewId::parse("public").unwrap(),
        base: RequestBase::Main {
            review_base_oid: "base".to_string(),
        },
        main_ancestor_oid: "base".to_string(),
        event_id: "event_started".to_string(),
        now_unix: 2,
    }
}

pub async fn start_public_request(store: &MetadataStore) {
    store
        .requests()
        .start_request(public_start_input())
        .await
        .unwrap();
    store
        .requests()
        .set_request_head_for_tests("req_1", "head", 3)
        .await
        .unwrap();
}
