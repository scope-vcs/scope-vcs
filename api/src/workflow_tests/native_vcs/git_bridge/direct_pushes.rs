use super::*;
use crate::{git::upload::pkt_line, vcs::SlabReads};
use request_tips::request_oid;
use sha1::{Digest as _, Sha1};
use stale_reads::PausedReads;
use tokio::sync::Semaphore;

const MAIN: &str = "refs/heads/main";
const TO_MAIN: &str = "HEAD:refs/heads/main";
const TO_DRAFT: &str = "+HEAD:refs/requests/draft";

fn sealed(mut pack: Vec<u8>) -> Vec<u8> {
    let checksum = Sha1::digest(&pack);
    pack.extend_from_slice(&checksum);
    pack
}

impl ViewRepo {
    async fn tree(&self, dir: &str, revision: &str) -> String {
        let tree = format!("{revision}^{{tree}}");
        self.ok(dir, None, &["rev-parse", &tree]).await
    }

    async fn staged(&self, dir: &str, message: &str) {
        self.ok(dir, None, &["add", "-A"]).await;
        self.ok(dir, None, &["commit", "--quiet", "-m", message])
            .await;
    }

    async fn lands_on(&self, direct: &Self, (dir, bearer, view): (&str, &str, &str), to: &str) {
        let sent = self.tree(dir, "HEAD").await;
        let push = ["push", "--quiet", &direct.url(view), to];
        self.ok(dir, Some(bearer), &push).await;
        let (_, git_ref) = to.split_once(':').unwrap();
        let fetch = ["fetch", "--quiet", &self.url(view), git_ref];
        self.ok(dir, Some(bearer), &fetch).await;
        assert_eq!(self.tree(dir, "FETCH_HEAD").await, sent, "{view} {to}");
        let reset = ["reset", "--quiet", "--hard", "FETCH_HEAD"];
        self.ok(dir, None, &reset).await;
    }

    async fn written(&self, dir: &str, kind: &str, body: &[u8]) -> String {
        fs::write(self.dir("object"), body).unwrap();
        let file = self.dir("object");
        let write = ["hash-object", "-w", "--literally", "-t", kind];
        let write = [&write[..], &[file.to_str().unwrap()]].concat();
        self.ok(dir, None, &write).await
    }

    async fn commit_of(&self, dir: &str, files: &[(&str, &str, &str)], parents: &[&str]) -> String {
        let mut body = Vec::new();
        for (mode, name, oid) in files {
            body.extend(format!("{mode} {name}\0").into_bytes());
            body.extend(hex::decode(oid).unwrap());
        }
        let tree = self.written(dir, "tree", &body).await;
        let parents = parents.iter().map(|parent| format!("parent {parent}\n"));
        let commit = format!(
            "tree {tree}\n{}author a <a> 0 +0000\ncommitter a <a> 0 +0000\n\nodd\n",
            parents.collect::<String>()
        );
        self.written(dir, "commit", commit.as_bytes()).await
    }

    async fn packed(&self, dir: &str, commits: &[&str], left_out: &[&str]) -> Vec<u8> {
        let mut wanted = String::new();
        for commit in commits {
            let tree = self.tree(dir, commit).await;
            wanted.push_str(&format!("{commit}\n{tree}\n"));
            let listed = self.git(dir, None, &["ls-tree", &tree]).await;
            for line in String::from_utf8_lossy(&listed.stdout).lines() {
                let oid = line.split_whitespace().nth(2).unwrap();
                if self.has_object(dir, oid).await && !left_out.contains(&oid) {
                    wanted.push_str(&format!("{oid}\n"));
                }
            }
        }
        self.pack_objects(dir, &["--missing=allow-any"], &wanted)
    }

    async fn upload(
        &self,
        (bearer, view): (&str, &str),
        (git_ref, old, new): (&str, &str, &str),
        (pack, length_known): (&[u8], bool),
    ) -> (StatusCode, String) {
        let command = format!("{old} {new} {git_ref}\0report-status\n");
        let mut body = pkt_line(command.as_bytes());
        body.extend_from_slice(b"0000");
        body.extend(pack);
        let mut request = Request::builder()
            .method("POST")
            .uri(format!("/git/{view}/{TEST_REPO_ID}/git-receive-pack"))
            .header(AUTHORIZATION, bearer)
            .header("content-type", "application/x-git-receive-pack-request");
        if length_known {
            request = request.header("content-length", body.len());
        }
        let request = request.body(Body::from(body)).unwrap();
        let response = self.app().oneshot(request).await.unwrap();
        let status = response.status();
        let answer = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
        (status, String::from_utf8_lossy(&answer).into_owned())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn small_pushes_build_no_repository_and_save_what_was_sent() {
    let bridge = ViewRepo::serve(native().await).await;
    let (owner, member) = (owner(), member());
    let native = &bridge.native;
    native.seed_main().await;
    let files: &[(&str, &[u8])] = &[
        ("/foo", b"file\n"),
        ("/foo.txt", b"dot\n"),
        ("/foo-bar/a", b"dash\n"),
        ("/deep/er/only", b"alone\n"),
        ("/secret/deep/key", b"hidden\n"),
    ];
    native.push_files("private", &owner, files).await;
    for (view, bearer) in [("private", &owner), ("public", &member)] {
        bridge.clone_ok(view, Some(bearer), view).await;
    }
    let direct = bridge.without_repositories().await;
    let whole = ("private", owner.as_str(), "private");
    let open = ("public", member.as_str(), "public");

    let edits = [("README.md", "edited\n"), ("n/\u{e9} w/new", "")];
    bridge.commit("private", &edits, "Edit\n\nBody\n\n").await;
    bridge.lands_on(&direct, whole, TO_MAIN).await;
    let message = ["log", "-1", "--format=%B"];
    assert_eq!(bridge.ok("private", None, &message).await, "Edit\n\nBody");

    let dir = bridge.dir("private");
    fs::remove_file(dir.join("foo")).unwrap();
    fs::remove_dir_all(dir.join("deep")).unwrap();
    fs::rename(dir.join("foo.txt"), dir.join("moved.txt")).unwrap();
    bridge
        .commit("private", &[("foo/inside", "folder\n")], "Reshape")
        .await;
    fs::write(dir.join("deep"), "file now\n").unwrap();
    std::os::unix::fs::symlink("deep", dir.join("link")).unwrap();
    std::os::unix::fs::symlink("gone", dir.join("secret/deep/link")).unwrap();
    let executable = std::os::unix::fs::PermissionsExt::from_mode(0o755);
    fs::set_permissions(dir.join("README.md"), executable).unwrap();
    bridge.staged("private", "Reshape more").await;
    bridge.lands_on(&direct, whole, TO_MAIN).await;
    let mode = ["ls-tree", "HEAD", "README.md"];
    let mode = bridge.ok("private", None, &mode).await;
    assert!(mode.starts_with("100755"), "{mode}");

    bridge.pull("public", &member).await;
    assert!(!bridge.files("public").await.join("\n").contains("secret"));
    bridge
        .commit("public", &[("foo-bar/a", "outside\n")], "Outside")
        .await;
    bridge.lands_on(&direct, open, TO_MAIN).await;
    bridge.pull("private", &owner).await;
    for (dir, view) in [("private", "private"), ("public", "public")] {
        let tip = bridge.ok(dir, None, &["rev-parse", "HEAD"]).await;
        let rebuilt = format!("{view}-rebuilt");
        bridge
            .assert_matches_a_rebuild((dir, view), &tip, &rebuilt)
            .await;
    }

    native.start_request_id(&member, "draft", "public").await;
    bridge
        .ok("public", None, &["checkout", "-q", "HEAD~1"])
        .await;
    bridge.commit("public", &[("one", "1\n")], "One").await;
    bridge.lands_on(&direct, open, TO_DRAFT).await;
    bridge.commit("public", &[("two", "2\n")], "Two").await;
    bridge.lands_on(&direct, open, TO_DRAFT).await;
    let rebase = ["rebase", "--quiet", "origin/main"];
    bridge.pull_main("public", &member).await;
    bridge.ok("public", None, &rebase).await;
    bridge.lands_on(&direct, open, TO_DRAFT).await;
    let listed = bridge.listed(Some(&member), "public").await;
    assert_eq!(listed, bridge.rebuilt(Some(&member), "public").await);
}

impl ViewRepo {
    async fn pull_main(&self, dir: &str, bearer: &str) {
        let fetch = ["fetch", "--quiet", "origin"];
        self.ok(dir, Some(bearer), &fetch).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn small_changes_to_large_files_build_no_repository() {
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    let native = &bridge.native;
    let [edited, moved] = [5, 6].map(|seed| slabs::large(3 * 512 * 1024, seed));
    let files = [("/edited", &edited[..]), ("/moved", &moved[..])];
    native.push_files("private", &owner, &files).await;
    bridge.clone_ok("private", Some(&owner), "writer").await;
    let direct = bridge.without_repositories().await;
    let whole = ("writer", owner.as_str(), "private");

    let writer = bridge.dir("writer");
    fs::write(writer.join("edited"), &edited[..100 * 1024]).unwrap();
    bridge.staged("writer", "Shorten").await;
    bridge.lands_on(&direct, whole, TO_MAIN).await;

    native.start_request_id(&owner, "draft", "private").await;
    fs::rename(writer.join("moved"), writer.join("renamed")).unwrap();
    bridge.staged("writer", "Rename").await;
    bridge.lands_on(&direct, whole, TO_DRAFT).await;
    bridge.commit("writer", &[("small", "1\n")], "Small").await;
    bridge.lands_on(&direct, whole, TO_DRAFT).await;
    let listed = bridge.listed(Some(&owner), "private").await;
    assert_eq!(listed, bridge.rebuilt(Some(&owner), "private").await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn uploads_git_refuses_are_refused_alike_and_never_read_directly() {
    let bridge = ViewRepo::serve(native().await).await;
    let (owner, member) = (owner(), member());
    let native = &bridge.native;
    native.seed_main().await;
    let shown: &[(&str, &[u8])] = &[("/a", b"a\n"), ("/b", b"b\n")];
    native.push_files("private", &owner, shown).await;
    bridge.clone_ok("private", Some(&owner), "private").await;
    let secret = "HEAD:secret/key.txt";
    let secret = bridge.ok("private", None, &["rev-parse", secret]).await;
    let dir = "public";
    bridge.clone_ok(dir, Some(&member), dir).await;
    let direct = bridge.without_repositories().await;
    let main = bridge.ok(dir, None, &["rev-parse", "HEAD"]).await;
    let older = bridge.ok(dir, None, &["rev-parse", "HEAD~1"]).await;
    let a = bridge.ok(dir, None, &["rev-parse", "HEAD:a"]).await;
    let b = bridge.ok(dir, None, &["rev-parse", "HEAD:b"]).await;
    let folder = bridge.tree(dir, "HEAD").await;
    let new = bridge.written(dir, "blob", b"new\n").await;
    let gone = "1".repeat(40);
    let (file, main_only) = ("100644", [main.as_str()]);
    let commit = |files: Vec<(&'static str, &'static str, String)>, parents: Vec<String>| {
        let bridge = &bridge;
        async move {
            let files = files
                .iter()
                .map(|(mode, name, oid)| (*mode, *name, oid.as_str()));
            let parents = parents.iter().map(String::as_str).collect::<Vec<_>>();
            bridge
                .commit_of(dir, &files.collect::<Vec<_>>(), &parents)
                .await
        }
    };
    let onto_main = || vec![main.clone()];
    let good = commit(vec![(file, "a", new.clone())], onto_main()).await;
    let whole = bridge.packed(dir, &[&good], &[]).await;
    let body = &whole[..whole.len() - 20];
    let mut flipped = whole.clone();
    flipped[body.len() / 2] ^= 0x55;
    let mut inside = body.to_vec();
    inside[body.len() - 6] ^= 0x55;
    let mut unchecked = body.to_vec();
    *unchecked.last_mut().unwrap() ^= 0x55;
    let mut counted = body.to_vec();
    counted[11] += 1;
    let mut refused = vec![
        ("a flipped byte", good.clone(), flipped),
        ("a damaged file", good.clone(), sealed(inside)),
        ("a damaged file check", good.clone(), sealed(unchecked)),
        (
            "a cut upload",
            good.clone(),
            sealed(body[..body.len() - 9].to_vec()),
        ),
        ("one object too few", good.clone(), sealed(counted)),
    ];
    let odd = [
        ("a missing file", file, "a", gone.clone()),
        ("a hidden file's content", file, "a", secret.clone()),
        ("a folder saved as a file", file, "a", folder.clone()),
        ("a file saved as a folder", "40000", "a", new.clone()),
        ("a submodule", "160000", "a", gone.clone()),
        ("a path out of the project", file, "..", new.clone()),
        ("a file over a hidden folder", file, "secret", new.clone()),
    ];
    for (name, mode, path, oid) in odd {
        let odd = commit(vec![(mode, path, oid)], onto_main()).await;
        let pack = bridge.packed(dir, &[&odd], &[]).await;
        refused.push((name, odd, pack));
    }
    let earlier = commit(vec![(file, "a", gone.clone())], onto_main()).await;
    let after = commit(vec![(file, "a", new.clone())], vec![earlier.clone()]).await;
    let pack = bridge.packed(dir, &[&after, &earlier], &[]).await;
    refused.push(("a file missing from an earlier commit", after, pack));
    let twice = vec![(file, "a", new.clone()), (file, "a", b.clone())];
    let twice = commit(twice, onto_main()).await;
    let pack = bridge.packed(dir, &[&twice], &[]).await;
    refused.push(("a name listed twice", twice, pack));
    let rootless = commit(vec![(file, "a", new.clone())], Vec::new()).await;
    let pack = bridge.packed(dir, &[&rootless], &[]).await;
    refused.push(("unrelated history", rootless, pack));
    let behind = commit(vec![(file, "a", new.clone())], vec![older]).await;
    let pack = bridge.packed(dir, &[&behind], &[]).await;
    refused.push(("an older main", behind, pack));
    let tag = format!("object {main}\ntype commit\ntag t\ntagger a <a> 0 +0000\n\nt\n");
    let tag = bridge.written(dir, "tag", tag.as_bytes()).await;
    let pack = bridge.pack_objects(dir, &[], &tag);
    refused.push(("a tag", tag, pack));

    let as_member = (member.as_str(), "public");
    for (name, new, pack) in &refused {
        let update = (MAIN, main.as_str(), new.as_str());
        let (_, read) = direct.upload(as_member, update, (pack, true)).await;
        assert!(!read.contains(&format!("ok {MAIN}")), "{name}: {read}");
        let sized = bridge.upload(as_member, update, (pack, true)).await;
        let streamed = bridge.upload(as_member, update, (pack, false)).await;
        assert_eq!(sized, streamed, "{name}");
        assert!(
            !sized.1.contains(&format!("ok {MAIN}")),
            "{name}: {sized:?}"
        );
    }

    let merge = vec![main.clone(), good.clone()];
    let merge = commit(vec![(file, "a", a.clone())], merge).await;
    let b_again = b.clone();
    let unsorted = vec![(file, "b", b), (file, "a", new)];
    let unsorted = commit(unsorted, onto_main()).await;
    let old_mode = commit(vec![("100664", "a", b_again)], onto_main()).await;
    for (name, new) in [
        ("a merge", &merge),
        ("an unsorted folder", &unsorted),
        ("an old file mode", &old_mode),
    ] {
        let pack = bridge.packed(dir, &[new, &good], &[]).await;
        let update = (MAIN, main.as_str(), new.as_str());
        let (_, read) = direct.upload(as_member, update, (&pack, true)).await;
        assert!(!read.contains(&format!("ok {MAIN}")), "{name}: {read}");
    }
    assert_eq!(bridge.remote_main("public", &member).await, main_only[0]);
    let update = (MAIN, main.as_str(), good.as_str());
    let (_, read) = direct.upload(as_member, update, (&whole, true)).await;
    assert!(read.contains(&format!("ok {MAIN}")), "{read}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_upload_naming_what_was_current_before_never_replaces_newer_work() {
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    let native = &bridge.native;
    let as_owner = (owner.as_str(), "private");
    native.seed_main().await;
    native.start_request_id(&owner, "draft", "private").await;
    for dir in ["late", "rival"] {
        bridge.clone_ok("private", Some(&owner), dir).await;
    }
    let main = bridge.ok("late", None, &["rev-parse", "HEAD"]).await;
    let late = [("README.md", "late\n")];
    let late = bridge.commit("late", &late, "Late").await;
    let pack = bridge.pack("late", &late, &[&main]);
    let refused = async |git_ref: &str, old: &str| {
        let update = (git_ref, old, late.as_str());
        let sized = bridge.upload(as_owner, update, (&pack, true)).await;
        assert!(sized.1.contains(&format!("ng {git_ref}")), "{sized:?}");
        let streamed = bridge.upload(as_owner, update, (&pack, false)).await;
        assert_eq!(sized, streamed);
    };

    let mut seen = String::new();
    for contents in ["first\n", "newer\n"] {
        seen = bridge.listed(Some(&owner), "private").await;
        let rival = [("README.md", contents)];
        bridge.commit("rival", &rival, "Rival").await;
        bridge.push_ok("rival", &owner, "private", TO_DRAFT).await;
    }
    let current = bridge.listed(Some(&owner), "private").await;
    refused("refs/requests/draft", &request_oid(&seen, "draft")).await;
    assert_eq!(bridge.listed(Some(&owner), "private").await, current);

    native
        .push_files("private", &owner, &[("/README.md", b"rival\n")])
        .await;
    refused(MAIN, &main).await;
    let kept = native.main_file("/README.md").await;
    assert_eq!(kept.as_deref(), Some(&b"rival\n"[..]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_push_overtaken_while_it_is_read_saves_nothing() {
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    let native = &bridge.native;
    let large = slabs::large(300 * 1024, 5);
    native.seed_main().await;
    native
        .push_files("private", &owner, &[("/large", &large)])
        .await;
    bridge.clone_ok("private", Some(&owner), "writer").await;
    let rename = ["mv", "large", "renamed"];
    bridge.ok("writer", None, &rename).await;
    bridge.staged("writer", "Rename").await;

    for hides in [false, true] {
        let mut state = bridge.state().clone();
        let paused = Arc::new(PausedReads {
            stored: state.object_backend.clone(),
            reached: Semaphore::new(0),
            released: Semaphore::new(0),
        });
        state.object_backend = paused.clone();
        state.slab_reads = Arc::new(SlabReads::new(false));
        let slow = ViewRepo::serve(Native::of(state)).await;
        let url = slow.url("private");
        let push = ["push", &url, TO_MAIN];
        let overtake = async {
            paused.reached.acquire().await.unwrap().forget();
            if hides {
                let rules = [("/secret/**", "private"), ("/large", "private")];
                native.set_rules(&rules).await;
            } else {
                let rival: &[(&str, &[u8])] = &[("/large", b"rival\n")];
                native.push_files("private", &owner, rival).await;
            }
            paused.released.add_permits(1);
        };
        let (pushed, ()) = tokio::join!(bridge.git("writer", Some(&owner), &push), overtake);
        assert!(!pushed.status.success(), "{}", text(&pushed));
        assert!(native.main_file("/renamed").await.is_none());
        let latest = ["fetch", "--quiet", "--depth=1000000", "origin"];
        bridge.ok("writer", Some(&owner), &latest).await;
        let restart = ["reset", "--quiet", "--hard", "origin/main"];
        bridge.ok("writer", None, &restart).await;
        let kept = bridge.files("writer").await;
        assert!(kept.contains(&"large".to_string()), "{kept:?}");
        native
            .push_files("private", &owner, &[("/large", &large)])
            .await;
        bridge.ok("writer", Some(&owner), &latest).await;
        bridge.ok("writer", None, &restart).await;
        bridge.ok("writer", None, &rename).await;
        bridge.staged("writer", "Rename").await;
    }
    bridge.push_ok("writer", &owner, "private", TO_MAIN).await;
    bridge.clone_ok("private", Some(&owner), "after").await;
    let files = bridge.files("after").await;
    assert!(files.contains(&"renamed".to_string()), "{files:?}");
    assert!(!files.contains(&"large".to_string()), "{files:?}");
}
