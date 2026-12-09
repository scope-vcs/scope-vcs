use super::*;
use serde_json::json;

const PROJECTED: &str = "Projected public update";
const SEED: &str = "Seed the readme";
const PUBLISHED: &str = "publish the launch key";
const ROTATED: &str = "Rotate the launch key";
const GUIDE: &str = "Document the guide";

impl Native {
    async fn push_message(&self, (view, bearer): (&str, &str), files: &[&str], message: &str) {
        let blobs = files
            .iter()
            .map(|path| (*path, format!("{path} {message}\n").into_bytes()))
            .collect::<Vec<_>>();
        let ops = blobs
            .iter()
            .map(|(path, bytes)| upsert(path, bytes))
            .collect::<Vec<_>>();
        let ticket = self.prepare(view, bearer, &ops).await;
        let request = ApplyRequest {
            ticket_id: ticket.ticket_id,
            message: message.into(),
            ops,
            uploaded_objects: blobs.iter().map(|(_, bytes)| upload(bytes)).collect(),
        };
        let (status, body) = self.post("apply", view, Some(bearer), &request).await;
        assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&body));
    }
}

async fn mixed_history() -> Native {
    let native = native().await;
    let owner = owner();
    let mixed = ["/README.md", "/secret/plan.txt"];
    native
        .push_message(("private", &owner), &["/README.md"], SEED)
        .await;
    native
        .push_message(("private", &owner), &mixed, PUBLISHED)
        .await;
    native
        .push_message(("private", &owner), &mixed, ROTATED)
        .await;
    native
        .push_message(("public", &member()), &["/docs/guide.md"], GUIDE)
        .await;
    native
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_delta_sync_redacts_mixed_changes_for_partial_views() {
    let native = mixed_history().await;
    let credited = |synced: SyncResponse, zone_name: &str| {
        synced.deltas[&zone(zone_name)]
            .iter()
            .map(|delta| {
                let time = delta.occurred_at_unix > 0;
                (delta.author_id.clone(), delta.message.clone(), time)
            })
            .collect::<Vec<_>>()
    };
    let public = credited(native.sync("public", &member(), false).await, "public");
    let owner_handle = || "owner".to_string();
    assert_eq!(
        public,
        [
            (owner_handle(), SEED.to_string(), true),
            (String::new(), PROJECTED.to_string(), false),
            (String::new(), PROJECTED.to_string(), false),
            ("native-member".to_string(), GUIDE.to_string(), true),
        ]
    );
    let leaked = json!(public).to_string();
    assert!(!leaked.contains(&test_owner_id()), "{leaked}");

    let raw = credited(native.sync("private", &owner(), false).await, "public");
    assert_eq!(raw[1], (test_owner_id(), PUBLISHED.to_string(), true));
    let private = credited(native.sync("private", &owner(), false).await, "private");
    let expected = [PUBLISHED, ROTATED].map(|message| (test_owner_id(), message.to_string(), true));
    assert_eq!(private, expected);
}
