use super::requests::{paths, repo_uri};
use super::*;
use serde_json::Value;

const README: &[u8] = b"# public readme\n";
const LANDING: &[u8] = b"<h1>landing</h1>\n";
const LIB: &[u8] = b"pub fn public() {}\n";
const KEY: &[u8] = b"private key material\n";

impl Native {
    async fn get_json(&self, uri: &str, bearer: Option<&str>) -> (StatusCode, Value) {
        let (status, bytes) = self.call("GET", uri, bearer, None).await;
        let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, body)
    }

    async fn read_ok(&self, uri: &str, bearer: Option<&str>) -> Value {
        let (status, body) = self.get_json(uri, bearer).await;
        assert_eq!(status, StatusCode::OK, "{uri}: {body}");
        body
    }

    async fn seed_web_files(&self) {
        self.push_files(
            "private",
            &owner(),
            &[
                ("/README.md", README),
                ("/README.html", LANDING),
                ("/src/lib.rs", LIB),
                ("/secret/key.txt", KEY),
            ],
        )
        .await;
    }
}

fn entry_ids(page: &Value) -> Vec<String> {
    page["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["id"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn native_web_reads_serve_each_view_only_its_zones() {
    let native = native().await;
    native.seed_web_files().await;

    let full = native
        .read_ok(&repo_uri("files?view=private"), Some(&owner()))
        .await;
    assert_eq!(
        paths(&full),
        [
            "/README.html",
            "/README.md",
            "/secret/key.txt",
            "/src/lib.rs"
        ]
    );
    let key = full
        .as_array()
        .unwrap()
        .iter()
        .find(|file| file["path"] == "/secret/key.txt")
        .unwrap();
    assert_eq!(key["label"], "private");
    assert_eq!(key["oid"], blob_id(KEY).to_hex());

    for bearer in [Some(member()), None] {
        let public = native.read_ok(&repo_uri("files"), bearer.as_deref()).await;
        assert_eq!(
            paths(&public),
            ["/README.html", "/README.md", "/src/lib.rs"]
        );
        let content = native
            .read_ok(
                &repo_uri("files/content?path=src/lib.rs"),
                bearer.as_deref(),
            )
            .await;
        assert_eq!(content["content"]["text"], "pub fn public() {}\n");
        assert_eq!(content["label"], "public");
        let landing = native
            .read_ok(
                &repo_uri("files/content?path=README.html"),
                bearer.as_deref(),
            )
            .await;
        assert_eq!(landing["path"], "/README.html");
        assert_eq!(landing["content"]["text"], "<h1>landing</h1>\n");
        let (status, body) = native
            .get_json(
                &repo_uri("files/content?path=secret/key.txt"),
                bearer.as_deref(),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
        assert!(!body.to_string().contains("private key material"));
        let languages = native
            .read_ok(&repo_uri("languages"), bearer.as_deref())
            .await;
        assert!(languages.to_string().contains("Rust"), "{languages}");
    }

    let (status, _) = native
        .get_json(&repo_uri("files?view=private"), Some(&member()))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = native.get_json(&repo_uri("files?view=private"), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let secret = native
        .read_ok(
            &repo_uri("files/content?path=secret/key.txt"),
            Some(&owner()),
        )
        .await;
    assert_eq!(secret["content"]["text"], "private key material\n");
    assert_eq!(secret["label"], "private");
}

#[tokio::test]
async fn native_history_hides_changes_and_files_outside_the_view() {
    let native = native().await;
    let first = native
        .push_files(
            "private",
            &owner(),
            &[("/README.md", README), ("/secret/key.txt", KEY)],
        )
        .await;
    let rotated = b"rotated private key\n";
    let hidden = native
        .push_files("private", &owner(), &[("/secret/key.txt", rotated)])
        .await;
    let edited = b"# edited public readme\n";
    let last = native
        .push_files("public", &member(), &[("/README.md", edited)])
        .await;

    let full = native
        .read_ok(&repo_uri("history?view=private"), Some(&owner()))
        .await;
    assert_eq!(
        entry_ids(&full),
        [
            last.change_id.to_hex(),
            hidden.change_id.to_hex(),
            first.change_id.to_hex()
        ]
    );
    assert_eq!(full["head_oid"], last.change_id.to_hex());
    assert_eq!(full["entries"][2]["file_change_count"], 2);
    assert_eq!(full["entries"][0]["author"], "native-member");

    for bearer in [Some(member()), None] {
        let public = native
            .read_ok(&repo_uri("history"), bearer.as_deref())
            .await;
        assert_eq!(
            entry_ids(&public),
            [last.change_id.to_hex(), first.change_id.to_hex()]
        );
        assert_eq!(public["entries"][1]["file_change_count"], 1);
        assert_eq!(public["head_oid"], last.change_id.to_hex());
        assert!(!public.to_string().contains("secret"));

        let (status, body) = native
            .get_json(
                &repo_uri(&format!("history/{}", hidden.change_id.to_hex())),
                bearer.as_deref(),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");

        let entry = native
            .read_ok(
                &repo_uri(&format!("history/{}", first.change_id.to_hex())),
                bearer.as_deref(),
            )
            .await;
        assert_eq!(entry["newer_source_id"], last.change_id.to_hex());
        assert_eq!(entry["older_source_id"], Value::Null);
        assert_eq!(entry["files"].as_array().unwrap().len(), 1);
        assert_eq!(entry["files"][0]["path"], "/README.md");
        assert_eq!(entry["files"][0]["kind"], "Added");
        assert!(!entry.to_string().contains("secret"));

        let (status, _) = native
            .get_json(
                &repo_uri(&format!(
                    "history/{}/file-diff?path=secret/key.txt",
                    first.change_id.to_hex()
                )),
                bearer.as_deref(),
            )
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let diff = native
            .read_ok(
                &repo_uri(&format!(
                    "history/{}/file-diff?path=README.md",
                    last.change_id.to_hex()
                )),
                bearer.as_deref(),
            )
            .await;
        assert_eq!(diff["kind"], "Modified");
        assert_eq!(diff["old_content"]["text"], "# public readme\n");
        assert_eq!(diff["new_content"]["text"], "# edited public readme\n");
    }

    let entry = native
        .read_ok(
            &repo_uri(&format!(
                "history/{}?view=private",
                hidden.change_id.to_hex()
            )),
            Some(&owner()),
        )
        .await;
    assert_eq!(entry["files"][0]["path"], "/secret/key.txt");
    assert_eq!(entry["files"][0]["kind"], "Modified");
    assert_eq!(entry["files"][0]["label"], "private");
    let diff = native
        .read_ok(
            &repo_uri(&format!(
                "history/{}/file-diff?path=secret/key.txt&view=private",
                hidden.change_id.to_hex()
            )),
            Some(&owner()),
        )
        .await;
    assert_eq!(diff["old_content"]["text"], "private key material\n");
    assert_eq!(diff["new_content"]["text"], "rotated private key\n");
}

#[tokio::test]
async fn native_public_repository_is_listed_and_summarized_for_anonymous_readers() {
    let native = native().await;
    let (status, _) = native
        .get_json(
            &format!("/v1/repos/{TEST_REPO_OWNER}/{TEST_REPO_NAME}"),
            None,
        )
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    native.seed_web_files().await;
    let summary = native
        .read_ok(
            &format!("/v1/repos/{TEST_REPO_OWNER}/{TEST_REPO_NAME}"),
            None,
        )
        .await;
    assert_eq!(summary["id"], TEST_REPO_ID);
    let profile = native
        .read_ok(&format!("/v1/users/{TEST_REPO_OWNER}/repos"), None)
        .await;
    assert_eq!(profile["repositories"][0]["id"], TEST_REPO_ID, "{profile}");
}

#[tokio::test]
async fn native_web_file_content_uses_slab_range_reads_by_default_and_respects_kill_switch() {
    use axum::body::Bytes;
    use scope_storage::{ObjectBackend, ObjectRange};
    use std::{
        ops::Range,
        sync::atomic::{AtomicUsize, Ordering},
    };

    struct CountingBackend {
        inner: Arc<dyn ObjectBackend>,
        whole_reads: AtomicUsize,
        range_reads: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl ObjectBackend for CountingBackend {
        async fn put(&self, key: &str, bytes: Bytes) -> Result<(), scope_storage::BackendError> {
            self.inner.put(key, bytes).await
        }
        async fn begin(
            &self,
            key: &str,
        ) -> Result<scope_storage::MultipartUpload, scope_storage::BackendError> {
            self.inner.begin(key).await
        }
        async fn upload_part(
            &self,
            upload: &scope_storage::MultipartUpload,
            part_number: i32,
            bytes: Bytes,
        ) -> Result<scope_storage::UploadedPart, scope_storage::BackendError> {
            self.inner.upload_part(upload, part_number, bytes).await
        }
        async fn complete(
            &self,
            upload: scope_storage::MultipartUpload,
            parts: Vec<scope_storage::UploadedPart>,
        ) -> Result<(), scope_storage::BackendError> {
            self.inner.complete(upload, parts).await
        }
        async fn abort(
            &self,
            upload: scope_storage::MultipartUpload,
        ) -> Result<(), scope_storage::BackendError> {
            self.inner.abort(upload).await
        }
        async fn abort_incomplete(&self, key: &str) -> Result<(), scope_storage::BackendError> {
            self.inner.abort_incomplete(key).await
        }
        async fn read(
            &self,
            key: &str,
        ) -> Result<scope_storage::RemoteReader, scope_storage::BackendError> {
            self.whole_reads.fetch_add(1, Ordering::Relaxed);
            self.inner.read(key).await
        }
        async fn read_range(
            &self,
            key: &str,
            range: Range<u64>,
        ) -> Result<Option<ObjectRange>, scope_storage::BackendError> {
            self.range_reads.fetch_add(1, Ordering::Relaxed);
            self.inner.read_range(key, range).await
        }
        async fn delete(&self, key: &str) -> Result<(), scope_storage::BackendError> {
            self.inner.delete(key).await
        }
    }

    let base = native().await;
    let counting = Arc::new(CountingBackend {
        inner: Arc::new(scope_storage::FileBackend::new(base.state.data_dir.as_ref()).unwrap()),
        whole_reads: AtomicUsize::new(0),
        range_reads: AtomicUsize::new(0),
    });
    let mut state = base.state;
    state.object_backend = counting.clone();
    state.slab_reads = Arc::new(crate::vcs::SlabReads::new(
        crate::vcs::SlabRangeReadPolicy::WebDefault,
    ));
    let web_default = Native::of(state.clone());

    let mut files = Vec::new();
    for seed in 0_u8..6 {
        let mut content = String::with_capacity(140_000);
        let mut x = u64::from(seed)
            .wrapping_add(1)
            .wrapping_mul(0x9E37_79B9_7F4A_7C15);
        while content.len() < 140_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            content.push_str(&format!("{x:016x}\n"));
        }
        files.push((format!("/slab_{seed}.txt"), content.into_bytes()));
    }
    let refs = files
        .iter()
        .map(|(path, bytes)| (path.as_str(), bytes.as_slice()))
        .collect::<Vec<_>>();
    web_default.push_files("public", &owner(), &refs).await;

    let mut private_files = Vec::new();
    for seed in 10_u8..16 {
        let mut content = String::with_capacity(140_000);
        let mut x = u64::from(seed)
            .wrapping_add(1)
            .wrapping_mul(0x9E37_79B9_7F4A_7C15);
        while content.len() < 140_000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            content.push_str(&format!("{x:016x}\n"));
        }
        private_files.push((format!("/secret/private_{seed}.txt"), content.into_bytes()));
    }
    let private_refs = private_files
        .iter()
        .map(|(path, bytes)| (path.as_str(), bytes.as_slice()))
        .collect::<Vec<_>>();
    web_default
        .push_files("private", &owner(), &private_refs)
        .await;

    counting.whole_reads.store(0, Ordering::Relaxed);
    counting.range_reads.store(0, Ordering::Relaxed);
    let _tree = web_default.read_ok(&repo_uri("files"), None).await;
    assert_eq!(counting.whole_reads.load(Ordering::Relaxed), 0);
    assert_eq!(counting.range_reads.load(Ordering::Relaxed), 0);

    let (private_status, _) = web_default
        .get_json(&repo_uri("files/content?path=secret/private_10.txt"), None)
        .await;
    assert_eq!(private_status, StatusCode::NOT_FOUND);
    assert_eq!(counting.whole_reads.load(Ordering::Relaxed), 0);
    assert_eq!(counting.range_reads.load(Ordering::Relaxed), 0);

    let first = web_default
        .read_ok(&repo_uri("files/content?path=slab_0.txt"), None)
        .await;
    assert_eq!(
        first["content"]["text"].as_str().unwrap().as_bytes(),
        files[0].1.as_slice()
    );
    assert_eq!(counting.whole_reads.load(Ordering::Relaxed), 0);
    assert_eq!(counting.range_reads.load(Ordering::Relaxed), 1);

    counting.whole_reads.store(0, Ordering::Relaxed);
    counting.range_reads.store(0, Ordering::Relaxed);
    let second = web_default
        .read_ok(&repo_uri("files/content?path=slab_0.txt"), None)
        .await;
    assert_eq!(second["content"]["text"], first["content"]["text"]);
    assert_eq!(counting.whole_reads.load(Ordering::Relaxed), 0);
    assert_eq!(counting.range_reads.load(Ordering::Relaxed), 0);

    state
        .metadata
        .admin()
        .execute_for_tests(
            "UPDATE scope_vcs_objects SET slab_frame_index = NULL, slab_frame_offset = NULL;
             UPDATE scope_vcs_slabs SET wrapped_key = NULL, frame_table = NULL;",
        )
        .await
        .unwrap();
    let mut legacy_state = state.clone();
    legacy_state.slab_reads = Arc::new(crate::vcs::SlabReads::new(
        crate::vcs::SlabRangeReadPolicy::WebDefault,
    ));
    let legacy = Native::of(legacy_state);
    counting.whole_reads.store(0, Ordering::Relaxed);
    counting.range_reads.store(0, Ordering::Relaxed);
    let legacy_read = legacy
        .read_ok(&repo_uri("files/content?path=slab_0.txt"), None)
        .await;
    assert_eq!(legacy_read["content"]["text"], first["content"]["text"]);
    assert_eq!(counting.whole_reads.load(Ordering::Relaxed), 0);
    assert_eq!(counting.range_reads.load(Ordering::Relaxed), 3);

    let report = crate::native_slab_backfill::populate(
        &state.metadata.native_vcs(),
        TEST_REPO_ID,
        crate::native_slab_backfill::DEFAULT_BACKFILL_LIMIT,
        state.object_backend.as_ref(),
        |version| state.vcs_master_keys.get(version),
    )
    .await
    .unwrap();
    assert_eq!(report.slabs_scanned, 2);
    assert_eq!(report.slabs_populated, 2);
    assert_eq!(report.objects_populated, 12);
    assert_eq!(report.coverage.remaining_slabs, 0);
    assert_eq!(report.coverage.remaining_objects, 0);
    assert_eq!(report.coverage.wrapped_key_bytes, 120);
    assert!(report.coverage.frame_table_bytes > 0);

    let noop = crate::native_slab_backfill::populate(
        &state.metadata.native_vcs(),
        TEST_REPO_ID,
        crate::native_slab_backfill::DEFAULT_BACKFILL_LIMIT,
        state.object_backend.as_ref(),
        |version| state.vcs_master_keys.get(version),
    )
    .await
    .unwrap();
    assert_eq!(noop.slabs_scanned, 0);
    assert_eq!(noop.slabs_populated, 0);
    assert_eq!(noop.objects_populated, 0);

    let mut backfilled_state = state.clone();
    backfilled_state.slab_reads = Arc::new(crate::vcs::SlabReads::new(
        crate::vcs::SlabRangeReadPolicy::WebDefault,
    ));
    let backfilled = Native::of(backfilled_state);
    counting.whole_reads.store(0, Ordering::Relaxed);
    counting.range_reads.store(0, Ordering::Relaxed);
    let after_backfill = backfilled
        .read_ok(&repo_uri("files/content?path=slab_0.txt"), None)
        .await;
    assert_eq!(after_backfill["content"]["text"], first["content"]["text"]);
    assert_eq!(counting.whole_reads.load(Ordering::Relaxed), 0);
    assert_eq!(counting.range_reads.load(Ordering::Relaxed), 1);

    let mut disabled_state = state;
    disabled_state.slab_reads = Arc::new(crate::vcs::SlabReads::new(
        crate::vcs::SlabRangeReadPolicy::Disabled,
    ));
    let disabled = Native::of(disabled_state);
    counting.whole_reads.store(0, Ordering::Relaxed);
    counting.range_reads.store(0, Ordering::Relaxed);

    let third = disabled
        .read_ok(&repo_uri("files/content?path=slab_0.txt"), None)
        .await;
    assert_eq!(third["content"]["text"], first["content"]["text"]);
    assert_eq!(counting.whole_reads.load(Ordering::Relaxed), 1);
    assert_eq!(counting.range_reads.load(Ordering::Relaxed), 0);
}
