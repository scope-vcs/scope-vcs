use super::*;
use crate::db::MetadataStore;
use crate::db::requests::tests::{postgres_store, start_public_request};

const REQUESTS: usize = 1_500;
const ONLY_SUPERSEDED: usize = 1;
const NEVER_EVALUATED: usize = 2;
const RESULT_USED_BY_ANOTHER: usize = 3;
const USES_ANOTHERS_RESULT: usize = 4;
const HAS_AN_EARLIER_HEAD: usize = 5;
const EVALUATED: usize = 6;
const ALSO_EVALUATED: usize = 7;

fn oid(kind: &str, n: usize) -> String {
    format!("{kind}{n:0>39}")
}

fn head(n: usize) -> (String, String) {
    (format!("req_{n}"), oid("a", n))
}

async fn store_with_evaluated_requests() -> MetadataStore {
    let store = postgres_store();
    start_public_request(&store).await;
    for sql in [
        format!(
            "INSERT INTO scope_requests
             SELECT copy.* FROM scope_requests original, generate_series(2, {REQUESTS}) n,
                 LATERAL jsonb_populate_record(original, jsonb_build_object(
                     'id', 'req_' || n, 'name', 'change-' || n
                 )) copy
             WHERE original.id = 'req_1'"
        ),
        format!(
            "INSERT INTO scope_request_check_evaluations
            (id, request_id, revision_id, base_version, review_base_oid, head_oid, tested_oid,
             state, checks, created_at_unix, updated_at_unix)
         SELECT 'eval_' || kind || n, 'req_' || n, 'rev_' || n, 1, 'b' || lpad(n::text, 39, '0'),
                kind || lpad(n::text, 39, '0'), 'c' || lpad(n::text, 39, '0'),
                'no-checks', '[]', 1, 1
           FROM (SELECT split_part(id, '_', 2)::int AS n FROM scope_requests) request,
                (VALUES ('a'), ('d')) kinds(kind)
          WHERE n <> {NEVER_EVALUATED} AND (kind = 'a' OR n = {HAS_AN_EARLIER_HEAD})"
        ),
        format!(
            "UPDATE scope_requests SET current_check_evaluation_id =
            CASE id WHEN 'req_{USES_ANOTHERS_RESULT}' THEN 'eval_a{RESULT_USED_BY_ANOTHER}'
                    ELSE 'eval_a' || split_part(id, '_', 2) END
          WHERE id NOT IN ('req_{ONLY_SUPERSEDED}', 'req_{NEVER_EVALUATED}',
                           'req_{RESULT_USED_BY_ANOTHER}')"
        ),
        "VACUUM ANALYZE scope_requests".to_string(),
        "VACUUM ANALYZE scope_request_check_evaluations".to_string(),
    ] {
        store.admin().execute_for_tests(&sql).await.unwrap();
    }
    store
}

async fn request_pages_read(conn: &impl ConnectionTrait) -> i64 {
    conn.pg_scalar::<i64>(
        "SELECT pg_stat_get_xact_blocks_fetched('scope_requests'::regclass)",
        [],
    )
    .await
    .unwrap()
    .unwrap()
}

#[tokio::test]
async fn ci_lookups_return_only_each_requests_own_current_result_without_reading_every_request() {
    let store = store_with_evaluated_requests().await;
    let looked_up = [
        ONLY_SUPERSEDED,
        NEVER_EVALUATED,
        RESULT_USED_BY_ANOTHER,
        USES_ANOTHERS_RESULT,
        HAS_AN_EARLIER_HEAD,
        EVALUATED,
        ALSO_EVALUATED,
    ];
    let with_result = [HAS_AN_EARLIER_HEAD, EVALUATED, ALSO_EVALUATED];
    let earlier_head = (
        format!("req_{HAS_AN_EARLIER_HEAD}"),
        oid("d", HAS_AN_EARLIER_HEAD),
    );
    let anothers_head = (format!("req_{EVALUATED}"), oid("a", ALSO_EVALUATED));
    let heads = looked_up
        .map(head)
        .into_iter()
        .chain([earlier_head, anothers_head])
        .collect::<Vec<_>>();
    let tx = store.db.begin().await.unwrap();
    let before = request_pages_read(&tx).await;

    let mut found = evaluations_for_heads(&tx, &heads)
        .await
        .unwrap()
        .into_iter()
        .map(|evaluation| evaluation.id)
        .collect::<Vec<_>>();
    found.sort();
    assert_eq!(found, with_result.map(|n| format!("eval_a{n}")));

    for n in looked_up {
        let tested = evaluation_testing(&tx, &format!("req_{n}"), &oid("c", n))
            .await
            .unwrap()
            .map(|evaluation| evaluation.id);
        assert_eq!(
            tested,
            with_result.contains(&n).then(|| format!("eval_a{n}"))
        );
    }

    let read = request_pages_read(&tx).await - before;
    let all = store
        .db
        .pg_scalar::<i64>(
            "SELECT pg_relation_size('scope_requests') / current_setting('block_size')::bigint",
            [],
        )
        .await
        .unwrap()
        .unwrap();
    assert!(
        read < all,
        "looking up seven requests read {read} pages of a {all}-page table"
    );
}
