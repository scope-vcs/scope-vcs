use super::*;

impl OwnerRequest {
    async fn passing_long_ago() -> Self {
        let (native, fake) = connected_native(&[REQUIRED_CHECK]).await;
        let request = Self::start(native, fake, ("public", owner()), "early").await;
        request.revise("early\n").await;
        request.native.submit(&owner(), &request.request_id).await;
        request.settle().await;
        push_pass(&request.state, unix_now()).await;
        request
            .deliver(&[(1, REQUIRED_CHECK, Some("success"))])
            .await;
        request.look(&owner()).await;
        assert_eq!(request.reads(), 1, "a recent result needs no early read");
        let aged = "UPDATE scope_github_check_refreshes
                       SET applied_read_started_at_unix = applied_read_started_at_unix - 120";
        request
            .state
            .metadata
            .admin()
            .execute_for_tests(aged)
            .await
            .unwrap();
        request
    }

    async fn look(&self, bearer: &str) {
        let shown = checks(&self.state, &self.request_id, bearer).await;
        assert_eq!(shown["outcome"], "clear");
        self.state.check_confirmations.settled().await;
    }

    fn reads(&self) -> usize {
        self.fake.check_run_reads.load(Ordering::SeqCst)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_merge_uses_the_read_that_looking_at_the_request_started() {
    let request = OwnerRequest::passing_long_ago().await;
    let (state, fake) = (&request.state, &request.fake);
    let outsider =
        scope_postgres::db::scope_user_id_for_auth_identity("clerk", CONTRIBUTOR_SUBJECT);
    insert_test_user(state, test_user(outsider, "public", "public@example.com")).await;
    request.look(&contributor()).await;
    assert_eq!(request.reads(), 1, "only someone who can merge starts one");

    let unanswered = fake.check_run_answers.write().await;
    let shown = request.checks().await;
    assert_eq!(shown["mergeability"]["status"], "Ready");
    request.checks().await;
    let merging = [(), ()].map(|()| tokio::spawn(merge(state, &request.request_id).send()));
    drop(unanswered);
    let mut merged = 0;
    for merge in merging {
        merged += usize::from(merge.await.unwrap().status() == StatusCode::OK);
    }
    assert_eq!(merged, 1);
    assert_eq!(request.reads(), 2, "both merges and both looks share it");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_check_that_turned_red_unannounced_blocks_the_merge_after_an_early_read() {
    let request = OwnerRequest::passing_long_ago().await;
    request
        .report(&[
            (1, REQUIRED_CHECK, Some("success")),
            (2, REQUIRED_CHECK, Some("failure")),
        ])
        .await;
    request.look(&owner()).await;
    let refused = merge(&request.state, &request.request_id);
    assert_eq!(
        refused.expect(StatusCode::CONFLICT).await["message"],
        "a required result did not succeed"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_early_read_is_not_repeated_and_never_confirms_a_merge() {
    let request = OwnerRequest::passing_long_ago().await;
    let (state, unavailable) = (&request.state, &request.fake.check_runs_unavailable);
    unavailable.store(true, Ordering::SeqCst);
    request.look(&owner()).await;
    request.look(&owner()).await;
    assert_eq!(request.reads(), 2);
    merge(state, &request.request_id)
        .expect(StatusCode::SERVICE_UNAVAILABLE)
        .await;
    assert_eq!(request.reads(), 3);
    unavailable.store(false, Ordering::SeqCst);
    merge(state, &request.request_id).ok().await;
    assert_eq!(request.reads(), 4);
}
