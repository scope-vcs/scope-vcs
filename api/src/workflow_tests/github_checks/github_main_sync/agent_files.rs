use super::*;
use scope_domain::policy::ScopePath;
use scope_vcs::DeltaOp;

impl Synced {
    async fn holding(files: &[(&str, &str)]) -> Self {
        let synced = Self::empty().await;
        synced.commit("first", files);
        synced.push();
        synced.enable(true).await;
        assert_eq!(synced.sync().await, Value::Null);
        synced
    }

    async fn scope_move(&self, from: &str, to: &str) {
        let gone = DeltaOp::Delete {
            path: ScopePath::parse(from).unwrap(),
        };
        let ops = [gone, upsert(to, FILE.as_bytes())];
        let uploads = vec![upload(FILE.as_bytes())];
        self.native.push("private", &owner(), &ops, uploads).await;
    }

    async fn conflict_request(&self) -> (String, Vec<String>) {
        let status = self.status().await;
        let id = status["conflict_request_id"].as_str().unwrap().to_string();
        let changes = self.native.changes(&owner(), &id, "").await;
        (id, changed_paths(&changes))
    }

    async fn resolve(&self, id: &str, text: &str) {
        let files = [("/a.txt", text.as_bytes())];
        let to = ("private", owner());
        self.native.revise_files((to.0, &to.1), id, &files).await;
        let (merged, body) = self.native.merge_request(id).await;
        assert_eq!(merged, StatusCode::OK, "{body}");
    }

    async fn bind_conflict(&self, git_oid: &str, request_id: &str) {
        let bind = format!(
            "INSERT INTO scope_github_main_merges
                (repo_id, github_repository_id, git_oid, request_id)
             VALUES ('{TEST_REPO_ID}', {GITHUB_REPOSITORY_ID}, '{git_oid}', '{request_id}')"
        );
        self.sql(&bind).await;
    }

    async fn requests_started(&self) -> usize {
        let requests = self.state.metadata.requests();
        let events = requests.request_events_for_tests().await.unwrap();
        let started = events.into_iter().map(|event| event.request_id);
        started.collect::<std::collections::BTreeSet<_>>().len()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_owner_push_of_agent_files_reaches_github_and_can_settle_a_paused_sync() {
    let synced = Synced::empty().await;
    synced.commit("first", &[("a.txt", FILE), ("CLAUDE.md", "one\n")]);
    let imported = synced.push();
    synced.enable(true).await;
    assert_eq!(synced.sync().await, Value::Null);
    synced.scope_push("/CLAUDE.md", "two\n").await;
    synced.publish().await;
    assert_eq!(synced.revision("main^"), imported);
    let on_github = |path| github_file(&synced.fake, "main", path);
    assert_eq!(on_github("CLAUDE.md").as_deref(), Some("two\n"));
    let scope_main = native_main_oid(&synced.state).await;
    assert_eq!(synced.notified_sync().await, Value::Null);
    assert_eq!(native_main_oid(&synced.state).await, scope_main);

    for (path, extra, on_scope) in [
        ("CLAUDE.md", "b.txt", None),
        ("CLAUDE.md", "c.txt", Some("scope's rules\n")),
        ("AGENTS.md", "d.txt", Some("scope's rules\n")),
    ] {
        synced.pull();
        let stored = format!("/{path}");
        if let Some(on_scope) = on_scope {
            synced.scope_push(&stored, on_scope).await;
        }
        let rules = format!("GitHub's rules with {extra}\n");
        synced.commit("rules", &[(path, &rules), (extra, "new\n")]);
        let github = synced.push();
        let refused = synced.notified_sync().await.to_string();
        assert!(refused.contains(&stored), "{refused}");
        assert!(
            refused.contains("exactly the same on Scope main"),
            "{refused}"
        );
        assert_eq!(synced.status().await["state"], "failed");
        assert_eq!(synced.requests_started().await, 0);
        assert_eq!(synced.scope_file(&format!("/{extra}")).await, None);
        synced.publish().await;
        assert_eq!(synced.main(), github);

        synced.scope_push(&stored, &rules).await;
        synced.publish().await;
        assert_eq!(synced.sync().await, Value::Null);
        let brought = synced.scope_file(&format!("/{extra}")).await;
        assert_eq!(brought.as_deref(), Some("new\n"));
        synced.publish().await;
        synced.assert_fast_forwarded_from(&github);
        assert_eq!(on_github(path), Some(rules));
    }

    synced.pull();
    synced.scope_push("/a.txt", "scope\n").await;
    synced.commit("elsewhere", &[("a.txt", "github\n")]);
    synced.push();
    assert!(synced.notified_sync().await.is_string());
    let status = synced.status().await;
    let request_id = status["conflict_request_id"].as_str().unwrap();
    let changes = synced.native.changes(&owner(), request_id, "").await;
    assert_eq!(changed_paths(&changes), ["a.txt"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conflict_beside_an_agent_file_opens_its_request_once_the_owner_brought_that_file_in() {
    let synced = Synced::empty().await;
    let rules = ("CLAUDE.md", "GitHub's rules\n");
    synced.commit("first", &[("a.txt", FILE), ("CLAUDE.md", "one\n")]);
    synced.push();
    synced.enable(true).await;
    assert_eq!(synced.sync().await, Value::Null);
    synced
        .scope_push("/a.txt", &FILE.replace("one", "scope"))
        .await;
    let first = synced.commit("rules", &[("a.txt", &FILE.replace("one", "github")), rules]);
    synced.push();
    let native = &synced.native;
    let left_behind = native
        .start_request_id(&owner(), "left-behind", "private")
        .await;
    synced.bind_conflict(&first, &left_behind).await;
    let refused = synced.notified_sync().await.to_string();
    assert!(refused.contains("/CLAUDE.md"), "{refused}");
    let status = synced.status().await;
    assert_eq!(status["state"], "failed");
    assert_eq!(status["conflict_request_id"], Value::Null);
    assert_eq!(synced.requests_started().await, 1);

    synced.scope_push("/CLAUDE.md", rules.1).await;
    synced.publish().await;
    assert!(synced.sync().await.is_string());
    let status = synced.status().await;
    assert_eq!(status["conflict_request_id"], left_behind);
    assert_eq!(synced.requests_started().await, 1);
    let changes = native.changes(&owner(), &left_behind, "").await;
    assert_eq!(changed_paths(&changes), ["a.txt"]);

    synced
        .scope_push("/CLAUDE.md", "the owner's newer rules\n")
        .await;
    let resolved = FILE.replace("one", "scope and github");
    let ops = vec![upsert("/a.txt", resolved.as_bytes())];
    let resolution = revision(ops, vec![upload(resolved.as_bytes())]);
    native
        .revise("private", &owner(), &left_behind, &resolution)
        .await;
    let (merged, body) = native.merge_request(&left_behind).await;
    assert_eq!(merged, StatusCode::OK, "{body}");
    synced.publish().await;
    synced.assert_fast_forwarded_from(&first);
    let on_github = |path| github_file(&synced.fake, "main", path);
    assert_eq!(on_github("a.txt"), Some(resolved));
    let newer = Some("the owner's newer rules\n");
    assert_eq!(on_github("CLAUDE.md").as_deref(), newer);
    assert_eq!(synced.sync().await, Value::Null);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_file_the_owner_combined_stays_combined_beside_a_conflict() {
    let synced = Synced::holding(&[("a.txt", FILE), ("CLAUDE.md", FILE)]).await;
    let scope = FILE.replace("one", "scope");
    synced.scope_push("/a.txt", &scope).await;
    let ours = FILE.replace("five", "scope");
    synced.scope_push("/CLAUDE.md", &ours).await;
    let theirs = FILE.replace("one", "github");
    synced.commit("rules", &[("a.txt", &theirs), ("CLAUDE.md", &theirs)]);
    let github = synced.push();
    let refused = synced.notified_sync().await.to_string();
    assert!(refused.contains("/CLAUDE.md"), "{refused}");
    assert_eq!(synced.requests_started().await, 0);

    let combined = theirs.replace("five", "scope");
    synced.scope_push("/CLAUDE.md", &combined).await;
    synced.publish().await;
    assert!(synced.sync().await.is_string());
    let (id, paths) = synced.conflict_request().await;
    assert_eq!(paths, ["a.txt"]);
    let resolved = FILE.replace("one", "both");
    synced.resolve(&id, &resolved).await;
    synced.publish().await;
    synced.assert_fast_forwarded_from(&github);
    let on_github = github_file(&synced.fake, "main", "CLAUDE.md");
    assert_eq!(on_github.as_deref(), Some(combined.as_str()));
    assert_eq!(synced.sync().await, Value::Null);
    let on_scope = synced.scope_file("/CLAUDE.md").await;
    assert_eq!(on_scope, Some(combined));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn moving_an_agent_file_on_scope_never_hides_an_edit_made_on_github() {
    let synced = Synced::holding(&[("a.txt", FILE), ("CLAUDE.md", FILE)]).await;
    let scope = FILE.replace("one", "scope");
    synced.scope_push("/a.txt", &scope).await;
    synced.scope_move("/CLAUDE.md", "/docs/CLAUDE.md").await;
    let theirs = FILE.replace("one", "github");
    synced.commit("rules", &[("a.txt", &theirs), ("CLAUDE.md", &theirs)]);
    synced.push();
    let refused = synced.notified_sync().await.to_string();
    assert!(refused.contains("/CLAUDE.md guides"), "{refused}");
    assert_eq!(synced.requests_started().await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_scope_turned_into_an_agent_file_never_hides_an_edit_made_on_github() {
    let synced = Synced::holding(&[("a.txt", FILE), ("notes.md", FILE)]).await;
    synced.scope_move("/notes.md", "/CLAUDE.md").await;
    synced.commit("clean", &[("b.txt", "b\n")]);
    synced.push();
    assert_eq!(synced.notified_sync().await, Value::Null);
    let theirs = FILE.replace("one", "github");
    synced.commit("edit", &[("a.txt", &theirs), ("notes.md", &theirs)]);
    synced.push();
    let scope = FILE.replace("one", "scope");
    synced.scope_push("/a.txt", &scope).await;
    let paused = synced.notified_sync().await.to_string();
    assert!(paused.contains("both changed notes.md."), "{paused}");
    assert_eq!(synced.requests_started().await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_open_conflict_request_outranks_a_later_agent_file_refusal() {
    let synced = Synced::holding(&[("a.txt", FILE), ("CLAUDE.md", "one\n")]).await;
    let scope = FILE.replace("one", "scope");
    synced.scope_push("/a.txt", &scope).await;
    synced.commit("plain", &[("a.txt", &FILE.replace("one", "github"))]);
    synced.push();
    assert!(synced.notified_sync().await.is_string());
    let (id, _) = synced.conflict_request().await;
    synced.commit("rules", &[("CLAUDE.md", "two\n")]);
    synced.push();
    let held = synced.notified_sync().await.to_string();
    assert!(held.contains("Resolve this in the request"), "{held}");
    assert_eq!(synced.conflict_request().await.0, id);
    synced.resolve(&id, &FILE.replace("one", "both")).await;
    synced.publish().await;
    let refused = synced.sync().await.to_string();
    assert!(refused.contains("/CLAUDE.md"), "{refused}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_file_deleted_on_github_and_edited_on_scope_is_never_settled_silently() {
    let synced = Synced::holding(&[("a.txt", FILE), ("CLAUDE.md", "one\n")]).await;
    let scope = FILE.replace("one", "scope");
    synced.scope_push("/a.txt", &scope).await;
    synced.scope_push("/CLAUDE.md", "the owner's rules\n").await;
    fs::remove_file(synced.github.path().join("CLAUDE.md")).unwrap();
    synced.commit("drop", &[("a.txt", &FILE.replace("one", "github"))]);
    synced.push();
    let refused = synced.notified_sync().await.to_string();
    assert!(refused.contains("/CLAUDE.md guides"), "{refused}");
    assert_eq!(synced.requests_started().await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_conflict_with_nothing_left_for_a_request_names_the_file_to_match() {
    for agent_file_changes in [false, true] {
        let synced = Synced::holding(&[("a.txt", FILE), ("CLAUDE.md", "one\n")]).await;
        let second = FILE.replace("one", "second");
        synced.scope_push("/a.txt", &second).await;
        synced.commit("clean", &[("b.txt", "b\n")]);
        synced.push();
        assert_eq!(synced.notified_sync().await, Value::Null);
        synced.commit("same", &[("a.txt", &second)]);
        if agent_file_changes {
            synced.commit("rules", &[("CLAUDE.md", "two\n")]);
            synced.scope_push("/CLAUDE.md", "two\n").await;
        }
        synced.push();
        let third = FILE.replace("one", "third");
        synced.scope_push("/a.txt", &third).await;
        let paused = synced.notified_sync().await.to_string();
        assert!(paused.contains("both changed a.txt."), "{paused}");
        let advice = "Make those files the same on both sides";
        assert!(paused.contains(advice), "{paused}");
        assert_eq!(synced.requests_started().await, 0);
        synced.scope_push("/a.txt", &second).await;
        synced.publish().await;
        assert_eq!(synced.sync().await, Value::Null);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn undoing_a_refused_file_on_github_and_pushing_to_scope_restarts_syncing() {
    let synced = Synced::holding(&[("a.txt", FILE), ("CLAUDE.md", "one\n")]).await;
    let rules = synced.github.path().join("CLAUDE.md");
    for (path, extra) in [("claude.md", "/b.txt"), ("CLAUDE.md", "/c.txt")] {
        synced.pull();
        if path == "CLAUDE.md" {
            fs::remove_file(&rules).unwrap();
            std::os::unix::fs::symlink("a.txt", &rules).unwrap();
            synced.commit("link", &[]);
        } else {
            synced.commit("near name", &[(path, "new\n")]);
        }
        synced.push();
        let refused = synced.notified_sync().await.to_string();
        assert!(refused.contains(&format!("/{path}")), "{refused}");
        let advice = "undo the change on GitHub, then push any change to Scope main";
        assert!(refused.contains(advice), "{refused}");
        assert!(!refused.contains("exactly the same"), "{refused}");

        let name = "user.name=Ada";
        let email = "user.email=ada@example.test";
        synced.git(&["-c", name, "-c", email, "revert", "--no-edit", "HEAD"]);
        let undone = synced.push();
        assert!(synced.notified_sync().await.is_string());
        synced.scope_push(extra, "scope\n").await;
        synced.publish().await;
        assert_eq!(synced.sync().await, Value::Null);
        synced.publish().await;
        synced.assert_fast_forwarded_from(&undone);
    }
}
