use super::*;
use crate::db::MetadataStore;
use crate::db::{requests::tests::postgres_store, start_public_request};
use scope_domain::repository::access::RepositoryAccessContext;
use sea_orm::{ConnectOptions, Database, DatabaseConnection};

const REQUESTS: u64 = 1_500;

async fn store_with_every_third_request_closed() -> (MetadataStore, RepositoryAccessContext) {
    let store = postgres_store();
    start_public_request(&store).await;
    for sql in [
        format!(
            "INSERT INTO scope_requests
             SELECT copy.* FROM scope_requests original, generate_series(1000, {}) n,
                 LATERAL jsonb_populate_record(original, jsonb_build_object(
                     'id', 'req_' || n, 'name', 'change-' || n, 'title', 'Change ' || n,
                     'description_markdown', repeat('Ordinary words about request ' || n || '. ', 20),
                     'submitted_at_unix', original.created_at_unix,
                     'closed_at_unix', CASE WHEN n % 3 = 0 THEN original.created_at_unix END,
                     'updated_at_unix', original.updated_at_unix + n
                 )) copy
             WHERE original.id = 'req_1'",
            999 + REQUESTS
        ),
        "VACUUM ANALYZE scope_requests".to_string(),
    ] {
        store.admin().execute_for_tests(&sql).await.unwrap();
    }
    let repo = store
        .repositories()
        .repository_access("owner", "repo", Some("user_owner"))
        .await
        .unwrap()
        .unwrap();
    (store, repo)
}

fn queue<'a>(
    repo: &'a RepositoryAccessContext,
    search: Option<&'a RequestSearch>,
) -> RequestQueueBootstrapQuery<'a> {
    RequestQueueBootstrapQuery {
        repo_id: &repo.record.id,
        viewer_user_id: Some("user_owner"),
        access: repo.access.clone(),
        views: &repo.views,
        request_views: None,
        search,
        limit: 2,
        now_unix: 10_000,
    }
}

async fn connection_that_reuses_plans(store: &MetadataStore) -> DatabaseConnection {
    let schema = store
        .db
        .pg_scalar::<String>("SELECT current_schema()::text", [])
        .await
        .unwrap()
        .unwrap();
    let mut options = ConnectOptions::new(store.direct_database_url.as_deref().unwrap());
    options.max_connections(1).set_schema_search_path(schema);
    let db = Database::connect(options).await.unwrap();
    db.execute_unprepared("SET plan_cache_mode = force_generic_plan")
        .await
        .unwrap();
    db
}

fn ids(rows: &[RequestQueueRow]) -> Vec<&str> {
    rows.iter().map(|row| row.request.id.as_str()).collect()
}

#[tokio::test]
async fn one_queue_load_fills_every_section_to_its_own_limit() {
    let (store, repo) = store_with_every_third_request_closed().await;
    let search = RequestSearch::parse("ordinary words").unwrap();
    for search in [None, Some(&search)] {
        let pages = store
            .requests()
            .request_queue_bootstrap_pages(queue(&repo, search))
            .await
            .unwrap();
        assert_eq!(ids(&pages.unclaimed), ["req_2498", "req_2497"]);
        assert_eq!(ids(&pages.done), ["req_2499", "req_2496"]);
        assert!(pages.active.is_empty() && pages.set_aside.is_empty());
    }
}

#[tokio::test]
async fn submitted_approaches_take_one_place_before_pagination_but_remain_searchable() {
    let (store, repo) = store_with_every_third_request_closed().await;
    store
        .admin()
        .execute_for_tests(
            "INSERT INTO scope_request_approaches (request_id, group_id) VALUES
            ('req_2497', 'req_2497'), ('req_2498', 'req_2497'), ('req_2496', 'req_2497'),
            ('req_2494', 'req_2494'), ('req_1', 'req_2494')",
        )
        .await
        .unwrap();
    let input = queue(&repo, None);
    let pages = store
        .requests()
        .request_queue_bootstrap_pages(input.clone())
        .await
        .unwrap();
    assert_eq!(ids(&pages.unclaimed), ["req_2497", "req_2495"]);
    assert_eq!(ids(&pages.done), ["req_2499", "req_2493"]);
    let decision = &pages.unclaimed[0];
    assert_eq!(decision.approach_ids, ["req_2497", "req_2498", "req_2496"]);
    assert_eq!(decision.open_approaches, 2);
    assert_eq!(decision.approach_title.as_deref(), Some("Change 2497"));

    let sections = [RequestQueueSection::Unclaimed];
    let next = read_queue_rows(store.db.as_ref(), &sections, Some(&decision.cursor), &input)
        .await
        .unwrap();
    assert_eq!(ids(&next), ["req_2495", "req_2494"]);
    assert!(next[1].approach_ids.is_empty());
    assert_eq!(next[1].open_approaches, 0);
    assert!(next[1].approach_title.is_none());

    let search = RequestSearch::parse("request 2498").unwrap();
    let results = store
        .requests()
        .request_queue_bootstrap_pages(queue(&repo, Some(&search)))
        .await
        .unwrap();
    assert_eq!(ids(&results.unclaimed), ["req_2498"]);
    assert_eq!(
        decision.cursor.updated_at_unix,
        results.unclaimed[0].request.updated_at_unix
    );
}

#[tokio::test]
async fn a_search_reads_only_its_matches_on_a_connection_that_reuses_plans() {
    async fn request_pages_read(conn: &impl ConnectionTrait) -> i64 {
        conn.pg_scalar::<i64>(
            "SELECT pg_stat_get_xact_blocks_fetched('scope_requests'::regclass)",
            [],
        )
        .await
        .unwrap()
        .unwrap()
    }

    let (store, repo) = store_with_every_third_request_closed().await;
    let search = RequestSearch::parse("request 1234").unwrap();
    let sections = [RequestQueueSection::Unclaimed, RequestQueueSection::Done];
    let db = connection_that_reuses_plans(&store).await;
    let snapshot = begin_request_search_snapshot(&db, Some(&search))
        .await
        .unwrap();

    let before = request_pages_read(&snapshot).await;
    let found = read_queue_rows(&snapshot, &sections, None, &queue(&repo, Some(&search)))
        .await
        .unwrap();
    let read = request_pages_read(&snapshot).await - before;

    assert_eq!(ids(&found), ["req_1234"]);
    assert!(read < 20, "one match read {read} pages of requests");
}
