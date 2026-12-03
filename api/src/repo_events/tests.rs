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
fn closing_ends_open_subscriptions_after_delivered_events_and_later_ones_at_once() {
    let bus = RepoChangeBus::default();
    let mut open = bus.subscribe("repo");
    bus.publish_event(event("repo"));

    bus.close();
    bus.publish_event(event("repo"));

    assert_eq!(open.try_recv().unwrap().event, event("repo"));
    for mut ended in [open, bus.subscribe("repo")] {
        assert!(matches!(
            ended.try_recv(),
            Err(broadcast::error::TryRecvError::Closed)
        ));
    }
}

#[test]
fn idle_channels_are_removed_and_recreated_on_subscribe() {
    let bus = RepoChangeBus::default();
    let receiver = bus.subscribe("repo");
    drop(receiver);
    bus.remove_if_idle("repo");

    let mut replacement = bus.subscribe("repo");
    bus.publish_event(event("repo"));

    assert_eq!(replacement.try_recv().unwrap().event, event("repo"));
}

#[test]
fn subscribers_share_one_request_lookup_per_published_event() {
    let bus = RepoChangeBus::default();
    let mut first = bus.subscribe("repo");
    let mut second = bus.subscribe("repo");
    bus.publish_event(event("repo"));
    bus.publish_event(event("repo"));

    let delivered = first.try_recv().unwrap();
    assert!(Arc::ptr_eq(
        &delivered.request,
        &second.try_recv().unwrap().request
    ));
    assert!(!Arc::ptr_eq(
        &delivered.request,
        &first.try_recv().unwrap().request
    ));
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
            reason: "repository-transferred".to_string()
        }
    ));
}

#[test]
fn generations_advance_only_for_changes_that_can_stale_cached_access_or_requests() {
    let bus = RepoChangeBus::default();
    let mut receiver = bus.subscribe("repo");
    let mut publish = |version, reason| {
        bus.publish_event(repository_change_event(
            &incarnation("repo"),
            version,
            reason,
        ));
        receiver.try_recv().unwrap()
    };
    let access = bus.access_generation("repo");

    let metadata = publish(1, RepoChangeReason::MetadataUpdated);
    assert_eq!(bus.access_generation("repo"), access);
    let pushed = publish(2, RepoChangeReason::PushReceived);
    let pushed_access = bus.access_generation("repo");
    assert_ne!(pushed_access, access);
    for delivered in [&metadata, &pushed] {
        assert!(Arc::ptr_eq(
            &bus.request_lookup(delivered),
            &delivered.request
        ));
    }

    let deleted = publish(3, RepoChangeReason::RequestDeleted);
    assert_eq!(bus.access_generation("repo"), pushed_access);
    assert!(!Arc::ptr_eq(&bus.request_lookup(&pushed), &pushed.request));
    assert!(Arc::ptr_eq(&bus.request_lookup(&deleted), &deleted.request));

    bus.notifications_lost();
    assert_ne!(bus.access_generation("repo"), pushed_access);
    let _resubscribed = bus.subscribe("repo");
    assert_ne!(bus.access_generation("repo"), pushed_access);
    assert!(!Arc::ptr_eq(
        &bus.request_lookup(&deleted),
        &deleted.request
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
fn replay_returns_the_repository_changes_received_after_since_less_clock_skew() {
    let mut recent = RecentRepoChanges::new(0);
    recent.record(&timeline("repo", 1), 10_000);
    recent.record(&timeline("other", 2), 20_000);
    recent.record(&timeline("repo", 3), 30_000);

    assert_eq!(
        recent.since("repo", 25_000, 40_000),
        Some(vec![timeline("repo", 3)])
    );
    assert_eq!(
        recent.since("repo", 14_000, 40_000),
        Some(vec![timeline("repo", 1), timeline("repo", 3)])
    );
    assert_eq!(
        recent.since("repo", 35_000, 40_000),
        Some(vec![timeline("repo", 3)]),
        "a change received exactly at the replay boundary is replayed"
    );
    assert_eq!(recent.since("quiet", 25_000, 40_000), Some(Vec::new()));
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
