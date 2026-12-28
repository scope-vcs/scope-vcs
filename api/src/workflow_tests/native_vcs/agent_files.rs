use super::{requests::revision, *};
use crate::workflow_tests::dependencies::analyze_main;

const RULES: &[u8] = b"Follow AGENTS.md\n";
const PROTECTED: &str = "only the repository owner can change it";
const PUBLIC: [&str; 4] = [
    "/.claude/settings.json",
    "/AGENTS.md",
    "/CLAUDE.md",
    "/docs/AGENTS.md",
];

fn file(path: &str) -> [(&str, &[u8]); 1] {
    [(path, RULES)]
}

fn delete(path: &str) -> DeltaOp {
    DeltaOp::Delete {
        path: ScopePath::parse(path).unwrap(),
    }
}

impl Native {
    async fn refuses(&self, view: &str, bearer: &str, op: DeltaOp, reason: &str) {
        let body = PrepareRequest {
            expected_zone_seqs: BTreeMap::new(),
            ops: vec![op],
            expected_incarnation_id: None,
        };
        let (status, answer) = self.post("prepare", view, Some(bearer), &body).await;
        let answer = String::from_utf8_lossy(&answer);
        assert_eq!(status, StatusCode::BAD_REQUEST, "{answer}");
        assert!(answer.contains(reason), "{answer}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_first_git_push_brings_agent_files_in_for_exactly_the_people_who_see_agents_md() {
    let bridge = ViewRepo::serve(native_with(RepoLifecycleState::AwaitingFirstPush).await).await;
    let native = &bridge.native;
    let early = PrepareRequest {
        expected_zone_seqs: BTreeMap::new(),
        ops: vec![upsert("/CLAUDE.md", RULES)],
        expected_incarnation_id: None,
    };
    let (status, _) = native
        .post("prepare", "public", Some(&member()), &early)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    bridge
        .ok("", None, &["init", "--quiet", "-b", "main", "seed"])
        .await;
    let rules = "Follow AGENTS.md\n";
    let files = [
        ("CLAUDE.md", rules),
        ("AGENTS.md", rules),
        (".claude/settings.json", rules),
        ("docs/AGENTS.md", rules),
        ("secret/CLAUDE.md", "private rules\n"),
        ("src/a.ts", "import '../.claude/hook';\n"),
        ("secret/.claude/b.ts", "import '../../src/a';\n"),
    ];
    bridge.commit("seed", &files, "Import").await;
    bridge
        .push_ok("seed", &owner(), "private", "HEAD:refs/heads/main")
        .await;

    let mut public = PUBLIC.map(str::to_string).to_vec();
    public.push("/src/a.ts".into());
    let opened = native.open("private", &owner()).await;
    assert_eq!(manifest_paths(&opened, "public"), public);
    assert_eq!(
        manifest_paths(&opened, "private"),
        ["/secret/.claude/b.ts", "/secret/CLAUDE.md"]
    );
    let opened = native.open("public", &member()).await;
    assert_eq!(manifest_paths(&opened, "public"), public);
    assert!(!opened.inline_manifests.contains_key(&zone("private")));

    let content = routes::REPO_FILE_CONTENT
        .replace("{owner}", TEST_REPO_OWNER)
        .replace("{repo}", TEST_REPO_NAME);
    let listing = routes::REPO_FILES
        .replace("{owner}", TEST_REPO_OWNER)
        .replace("{repo}", TEST_REPO_NAME);
    let outsider = bearer_header_for("user_outsider", "outsider@example.com");
    for (reader, sees_private) in [
        (None, false),
        (Some(outsider), false),
        (Some(member()), false),
        (Some(owner()), true),
    ] {
        let reader = reader.as_deref();
        for (path, shown) in [
            ("CLAUDE.md", true),
            ("AGENTS.md", true),
            ("secret/CLAUDE.md", sees_private),
        ] {
            let uri = format!("{content}?path={path}");
            let (status, _) = native.call("GET", &uri, reader, None).await;
            assert_eq!(status == StatusCode::OK, shown, "{sees_private} {path}");
        }
        let (status, listed) = native.call("GET", &listing, reader, None).await;
        assert_eq!(status, StatusCode::OK);
        let listed = String::from_utf8_lossy(&listed);
        assert!(listed.contains("CLAUDE.md"), "{listed}");
        assert_eq!(listed.contains("secret"), sees_private, "{listed}");
    }

    analyze_main(&native.state).await;
    let route = routes::repo_view_dependency_file(TEST_REPO_OWNER, TEST_REPO_NAME, "public");
    let map = native
        .json_ok("GET", &format!("{route}?path=src/a.ts"), &member(), None)
        .await;
    assert_eq!(map["status"], "Ready", "{map}");
    assert!(!map.to_string().contains("secret"), "{map}");

    bridge.clone_ok("public", None, "public").await;
    assert_eq!(bridge.read("public", "CLAUDE.md").as_deref(), Some(rules));
    let objects = bridge
        .ok("public", None, &["rev-list", "--objects", "--all"])
        .await;
    assert!(!objects.contains("secret"), "{objects}");
    bridge.clone_ok("private", Some(&owner()), "full").await;
    assert_eq!(
        bridge.read("full", "secret/CLAUDE.md").as_deref(),
        Some("private rules\n")
    );

    set_test_file_zones(&native.state, &[("/CLAUDE.md", "private")]).await;
    let opened = native.open("public", &member()).await;
    assert!(!manifest_paths(&opened, "public").contains(&"/CLAUDE.md".to_string()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_the_owner_changes_agent_files_once_main_has_content() {
    let native = native_with(RepoLifecycleState::AwaitingFirstPush).await;
    let early = native.start_request_id(&owner(), "early", "private").await;
    let change = revision(
        vec![upsert("/CLAUDE.md", b"changed")],
        vec![upload(b"changed")],
    );
    let revise = async |view: &str, bearer: &str, request: &str| {
        let (status, answer) = native.upload_revision(view, bearer, request, &change).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&answer).contains(PROTECTED));
    };
    revise("private", &owner(), &early).await;
    native
        .push_files("private", &owner(), &file("/CLAUDE.md"))
        .await;
    let maintainer = add_test_member(
        &native.state,
        ("user_full_pusher", "full-pusher", "full-pusher@example.com"),
        member_permissions(true, false),
    )
    .await;
    for (view, bearer) in [
        ("private", maintainer),
        ("public", owner()),
        ("public", member()),
    ] {
        for op in [
            upsert("/CLAUDE.md", b"changed"),
            delete("/CLAUDE.md"),
            upsert("/docs/CLAUDE.md", b"new"),
        ] {
            native.refuses(view, &bearer, op, PROTECTED).await;
        }
    }
    for raw in ["/claude.md", "/docs/agents.md"] {
        let near = upsert(raw, RULES);
        native
            .refuses("private", &owner(), near, "nearly matches")
            .await;
    }
    native
        .push_files("private", &owner(), &[("/CLAUDE.md", b"by the owner")])
        .await;
    revise("private", &owner(), &early).await;
    for (view, bearer) in [("private", owner()), ("public", member())] {
        let request = native.start_request_id(&bearer, view, view).await;
        revise(view, &bearer, &request).await;
    }
    assert_eq!(
        native.main_file("/CLAUDE.md").await.unwrap(),
        b"by the owner"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_owner_edits_moves_and_deletes_agent_files_only_by_pushing_main() {
    let bridge = ViewRepo::serve(native().await).await;
    let native = &bridge.native;
    let files = [
        ("/CLAUDE.md", RULES),
        ("/docs/CLAUDE.md", b"docs rules\n"),
        ("/docs/guide.md", b"guide\n"),
        ("/old/.claude/settings.json", b"{}\n"),
        ("/old/notes.md", b"notes\n"),
    ];
    native.push_files("private", &owner(), &files).await;
    native.start_request_id(&owner(), "rules", "private").await;
    bridge.clone_ok("private", Some(&owner()), "work").await;
    bridge.ok("work", None, &["mv", "docs", "guides"]).await;
    bridge.ok("work", None, &["rm", "-rq", "old"]).await;
    let edited = [("CLAUDE.md", "Read the tests.\n")];
    bridge.commit("work", &edited, "Tidy the rules").await;
    let before = bridge.frontier().await;
    let bearer = owner();
    let work = ("work", bearer.as_str(), "private");
    bridge
        .push_err(work, "HEAD:refs/requests/rules", PROTECTED)
        .await;
    assert_eq!(bridge.frontier().await, before);
    bridge
        .push_ok("work", &owner(), "private", "HEAD:refs/heads/main")
        .await;
    let opened = native.open("private", &owner()).await;
    assert_eq!(
        manifest_paths(&opened, "public"),
        ["/CLAUDE.md", "/guides/CLAUDE.md", "/guides/guide.md"]
    );
    assert_eq!(
        native.main_file("/CLAUDE.md").await.unwrap(),
        b"Read the tests.\n"
    );

    let pull = ["pull", "--quiet", "--rebase", "origin", "main"];
    bridge.ok("work", Some(&owner()), &pull).await;
    let runnable = ["update-index", "--chmod=+x", "CLAUDE.md"];
    bridge.ok("work", None, &runnable).await;
    let commit = ["commit", "--quiet", "-m", "Run the rules"];
    bridge.ok("work", None, &commit).await;
    let before = bridge.frontier().await;
    bridge
        .push_err(work, "HEAD:refs/heads/main", "as an ordinary file")
        .await;
    assert_eq!(bridge.frontier().await, before);
}

#[tokio::test]
async fn an_agent_file_push_whose_answer_was_lost_repeats_only_for_its_author() {
    let native = native_with(RepoLifecycleState::AwaitingFirstPush).await;
    let ops = [upsert("/CLAUDE.md", RULES)];
    let lost = native.prepare("private", &owner(), &ops).await;
    let missing = native
        .apply_raw(
            "private",
            &owner(),
            lost.ticket_id.clone(),
            &ops,
            Vec::new(),
        )
        .await;
    assert_ne!(missing.0, StatusCode::OK);
    let send = async || {
        let uploads = vec![upload(RULES)];
        native
            .apply_raw("private", &owner(), lost.ticket_id.clone(), &ops, uploads)
            .await
    };
    let (status, first) = send().await;
    assert_eq!(status, StatusCode::OK);
    let (status, again) = send().await;
    assert_eq!(status, StatusCode::OK);
    let read = |body: &[u8]| serde_json::from_slice::<ApplyResponse>(body).unwrap();
    assert_eq!(read(&first), read(&again));

    let maintainer = add_test_member(
        &native.state,
        ("user_full_pusher", "full-pusher", "full-pusher@example.com"),
        member_permissions(true, false),
    )
    .await;
    let other = [upsert("/docs/CLAUDE.md", RULES)];
    for (bearer, ops, expected) in [
        (maintainer, &ops, StatusCode::BAD_REQUEST),
        (owner(), &other, StatusCode::CONFLICT),
    ] {
        let (status, _) = native
            .apply_raw(
                "private",
                &bearer,
                lost.ticket_id.clone(),
                ops,
                vec![upload(RULES)],
            )
            .await;
        assert_eq!(status, expected);
    }
    assert_eq!(native.main_file("/docs/CLAUDE.md").await, None);
}
