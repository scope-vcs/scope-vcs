use super::*;

fn incarnation(repo_id: &str) -> RepositoryIncarnation {
    RepositoryIncarnation::new(repo_id, format!("repoi_{repo_id}"))
        .expect("test repository identity is valid")
}

fn event(repo_id: &str) -> RepoChangeEvent {
    repository_change_event(&incarnation(repo_id), 4, RepoChangeReason::PushReceived)
}

#[test]
fn notification_payload_suppresses_same_origin_and_forwards_other_origins() {
    let bus = RepoChangeBus::default();
    let mut receiver = bus.subscribe("repo");

    let local_payload = bus.notification_payload(&event("repo")).unwrap();
    bus.publish_notification_payload(&local_payload);
    assert!(matches!(
        receiver.try_recv(),
        Err(broadcast::error::TryRecvError::Empty)
    ));

    let external_payload = serde_json::to_string(&RepoChangeNotification {
        event: event("repo"),
        origin_id: "another-process".to_string(),
    })
    .unwrap();
    bus.publish_notification_payload(&external_payload);
    assert_eq!(receiver.try_recv().unwrap().event, event("repo"));
}

#[test]
fn only_listed_reasons_skip_access_revalidation_and_unknown_reasons_revalidate() {
    let skipped = RepoChangeReason::ALL
        .iter()
        .filter(|reason| !reason.affects_repository_access())
        .map(|reason| reason.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        skipped,
        [
            "metadata-updated",
            "request-deleted",
            "request-closed",
            "request-reopened",
            "request-started",
            "request-identity-edited",
            "request-work-changed",
            "request-links-changed",
            "request-invitee-left",
            "request-revised",
            "request-checks-updated",
            "request-stack-updated",
            "request-submitted",
            "request-rated",
            "request-invitee-added",
            "request-invitee-removed",
            "request-attention-changed",
            "github-connection-changed",
        ]
    );
    for &reason in RepoChangeReason::ALL {
        assert_eq!(RepoChangeReason::parse(reason.as_str()), Some(reason));
        assert_eq!(
            affects_repository_access(
                &repository_change_event(&incarnation("repo"), 1, reason).kind
            ),
            reason.affects_repository_access(),
            "{}",
            reason.as_str()
        );
    }
    assert!(affects_repository_access(
        &RepoChangeKind::RepositoryChanged {
            reason: "repository-transferred".to_string(),
            request_view: None,
        }
    ));
}

fn timeline(repo_id: &str, through_position: u64) -> RepoChangeEvent {
    request_timeline_change_event(
        &incarnation(repo_id),
        "request".to_string(),
        "discussion".to_string(),
        through_position,
        ViewId::parse("private").unwrap(),
    )
}

#[test]
fn replay_is_refused_when_changes_since_then_may_be_missing() {
    let retained = |recent: &mut RecentRepoChanges| {
        recent.record(&timeline("repo", 1), 200_000);
    };
    let mut started_late = RecentRepoChanges::new(150_000);
    retained(&mut started_late);
    let mut overflowed = RecentRepoChanges::new(0);
    for position in 0..=u64::try_from(RECENT_CHANGES_PER_REPO).unwrap() {
        overflowed.record(&timeline("repo", position), 180_000 + position);
    }
    let mut forgotten = RecentRepoChanges::new(0);
    retained(&mut forgotten);
    forgotten.forget(190_000);

    for (case, recent, since_ms) in [
        ("since precedes this process", &started_late, 152_000),
        (
            "since precedes the retention window",
            &RecentRepoChanges::new(0),
            124_000,
        ),
        ("since precedes an overflowed change", &overflowed, 182_000),
        ("since precedes lost notifications", &forgotten, 192_000),
    ] {
        assert_eq!(recent.since("repo", since_ms, 250_000), None, "{case}");
    }
    assert!(started_late.since("repo", 160_000, 250_000).is_some());
}

fn request_state(repo_id: &str, request_id: &str, view: &str) -> RepoChangeEvent {
    RepoChangeEvent {
        repo_id: repo_id.to_string(),
        incarnation_id: incarnation(repo_id).incarnation_id().to_string(),
        version: 0,
        kind: RepoChangeKind::RequestStateChanged {
            request_id: request_id.to_string(),
            view: ViewId::parse(view).unwrap().into(),
        },
    }
}

fn request_change(repo_id: &str, view: &str) -> RepoChangeEvent {
    RepoChangeEvent {
        kind: RepoChangeKind::RepositoryChanged {
            reason: RepoChangeReason::RequestRevised.as_str().to_string(),
            request_view: Some(ViewId::parse(view).unwrap().into()),
        },
        ..request_state(repo_id, "request", view)
    }
}

fn replayed_request_ids(events: &[RepoChangeEvent]) -> Vec<String> {
    events
        .iter()
        .map(|event| {
            if let RepoChangeKind::RequestStateChanged { request_id, view } = &event.kind {
                return format!("{request_id}@{}", view.as_str());
            }
            if let RepoChangeKind::RequestTimelineChanged {
                through_position, ..
            } = &event.kind
            {
                return format!("timeline@{through_position}");
            }
            if let RepoChangeKind::RepositoryChanged {
                reason,
                request_view: Some(view),
            } = &event.kind
            {
                return format!("{reason}@{}", view.as_str());
            }
            format!("{:?}", event.kind)
        })
        .collect()
}

#[test]
fn long_gap_replays_coalesced_changed_keys_instead_of_lagging() {
    let mut recent = RecentRepoChanges::new(0);
    recent.record(&request_state("repo", "req_a", "private"), 10_000);
    recent.record(&request_state("repo", "req_b", "private"), 20_000);
    recent.record(&request_state("repo", "req_a", "public"), 25_000);
    recent.record(&request_state("repo", "req_a", "private"), 30_000);
    recent.record(&request_state("other", "req_c", "private"), 30_500);
    for view in ["private", "public", "private"] {
        recent.record(&request_change("repo", view), 30_600);
    }
    for position in 0..400 {
        recent.record(&timeline("repo", position), 31_000 + position);
    }

    let now_ms = 900_000;
    assert_eq!(recent.since("repo", 15_000, now_ms), None);
    let replay = recent.replay_since("repo", 15_000, now_ms).unwrap();
    assert_eq!(
        replayed_request_ids(&replay),
        [
            "req_b@private",
            "req_a@public",
            "req_a@private",
            "request-revised@public",
            "request-revised@private",
            "timeline@399"
        ]
    );
    assert_eq!(
        replayed_request_ids(&recent.replay_since("repo", 500_000, now_ms).unwrap()),
        Vec::<String>::new()
    );
}

#[test]
fn coalesced_replay_lags_on_eviction_restart_or_lost_notifications() {
    let keys = u64::try_from(changed_keys::CHANGED_KEYS_PER_REPO).unwrap();
    let mut evicted = RecentRepoChanges::new(0);
    for index in 0..=keys {
        evicted.record(
            &request_state("repo", &format!("req_{index}"), "private"),
            10_000 + index * 1_000,
        );
    }
    let eviction_horizon_ms = 10_000 + 1;
    assert!(
        evicted
            .replay_since("repo", eviction_horizon_ms + REPLAY_CLOCK_SKEW_MS, 900_000)
            .is_some_and(|events| events.len() == usize::try_from(keys).unwrap())
    );

    let mut restarted = RecentRepoChanges::new(400_000);
    restarted.record(&request_state("repo", "req_a", "private"), 410_000);

    let mut lost = RecentRepoChanges::new(0);
    lost.record(&request_state("repo", "req_a", "private"), 10_000);
    lost.forget(20_000);
    lost.record(&request_state("repo", "req_b", "private"), 30_000);

    let mut crowded = RecentRepoChanges::new(0);
    for index in 0..=u64::try_from(changed_keys::CHANGED_KEY_REPOS).unwrap() {
        crowded.record(
            &request_state(&format!("repo_{index}"), "req_a", "private"),
            10_000 + index,
        );
    }

    for (case, recent, since_ms) in [
        ("a key was evicted after since", &evicted, 9_000),
        ("since precedes this process", &restarted, 390_000),
        ("since precedes lost notifications", &lost, 15_000),
        ("since precedes an evicted repository", &crowded, 12_000),
    ] {
        assert_eq!(
            recent.replay_since("repo", since_ms, 900_000),
            None,
            "{case}"
        );
    }
    assert_eq!(
        lost.replay_since("repo", 20_000 + REPLAY_CLOCK_SKEW_MS, 900_000),
        None
    );
    assert!(
        lost.replay_since("repo", 20_001 + REPLAY_CLOCK_SKEW_MS, 900_000)
            .is_some()
    );
    let last_repo = format!("repo_{}", changed_keys::CHANGED_KEY_REPOS);
    assert!(
        crowded
            .replay_since(&last_repo, 10_000 + REPLAY_CLOCK_SKEW_MS, 900_000)
            .is_some()
    );
}
