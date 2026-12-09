use super::*;

async fn record(store: &MetadataStore, parent: &Request, head: &str, contains: bool) -> Request {
    let now = parent.updated_at_unix + 1;
    let mut publication = input(parent, head, &format!("revision_{head}"), now);
    publication.git_facts.contains_old_head = contains;
    let base_version = parent.change().unwrap().base_version;
    store
        .requests()
        .record_request_revision_with_stack(publication, base_version, None, Vec::new())
        .await
        .unwrap();
    load(store, &parent.id).await
}

#[tokio::test]
async fn revision_lineage_contains_extended_pins_until_history_is_rewritten() {
    let store = crate::db::requests::tests::postgres_store();
    let main = RequestBase::Main {
        review_base_oid: "base".into(),
    };
    let parent = start(&store, "parent", main, 2).await;
    let latest = store.requests().latest_request_revision(&parent.id).await;
    let pinned = latest.unwrap().unwrap().id;
    let native = store.native_vcs();
    let lineage = |revision: String| {
        let parent_id = parent.id.clone();
        let native = native.clone();
        async move { native.request_lineage_contains(&parent_id, &revision).await }
    };
    assert!(lineage(pinned.clone()).await.unwrap());
    let extended = record(&store, &parent, "parent_extended", true).await;
    assert!(lineage(pinned.clone()).await.unwrap());
    let rewritten = record(&store, &extended, "parent_rewritten", false).await;
    assert!(!lineage(pinned.clone()).await.unwrap());
    let latest = store
        .requests()
        .latest_request_revision(&rewritten.id)
        .await;
    assert!(lineage(latest.unwrap().unwrap().id).await.unwrap());
    assert!(!lineage("revision_unknown".into()).await.unwrap());
}
