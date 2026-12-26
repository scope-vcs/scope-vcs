use super::{
    request_tips::{request_oid, restarted, restarted_without_contents},
    stale_reads::SAME_RULES,
    *,
};
use crate::git::upload::pkt_line;

const NOTHING_IN_COMMON: &[u8] = b"0014acknowledgments\n0008NAK\n0000";

fn incompressible(len: usize) -> Vec<u8> {
    let next = |state: &u64| {
        let state = state.wrapping_mul(6_364_136_223_846_793_005);
        Some(state.wrapping_add(1_442_695_040_888_963_407))
    };
    std::iter::successors(Some(1), next)
        .skip(1)
        .map(|state| (state >> 56) as u8)
        .take(len)
        .collect()
}

fn sends_a_pack(answer: &[u8]) -> bool {
    answer.windows(4).any(|window| window == b"PACK")
}

impl ViewRepo {
    async fn answer(
        &self,
        (bearer, view): (&str, &str),
        want: &str,
        offered: &[(&str, &str)],
        done: bool,
    ) -> Vec<u8> {
        let mut body = pkt_line(b"command=fetch\n");
        body.extend(b"0001");
        body.extend(pkt_line(b"thin-pack\n"));
        body.extend(pkt_line(format!("want {want}\n").as_bytes()));
        for (kind, oid) in offered {
            body.extend(pkt_line(format!("{kind} {oid}\n").as_bytes()));
        }
        if done {
            body.extend(pkt_line(b"done\n"));
        }
        body.extend(b"0000");
        let request = Request::builder()
            .method("POST")
            .uri(format!("/git/{view}/{TEST_REPO_ID}/git-upload-pack"))
            .header("Git-Protocol", "version=2")
            .header(AUTHORIZATION, bearer)
            .body(Body::from(body))
            .unwrap();
        let response = self.app().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        to_bytes(response.into_body(), 4 * 1024 * 1024)
            .await
            .unwrap()
            .to_vec()
    }

    async fn main_oid(&self, bearer: &str, view: &str) -> String {
        let listed = self.listed(Some(bearer), view).await;
        listed.split_whitespace().next().unwrap().to_string()
    }

    async fn assert_unknown(&self, reader: (&str, &str), wants: &[&str], hidden: &[&str]) {
        let after_restart = ViewRepo::serve(Native::of(restarted(self.state()))).await;
        let made_up = "f".repeat(40);
        for server in [self, &after_restart] {
            for want in wants {
                for oid in hidden.iter().chain([&made_up.as_str()]) {
                    let answer = server.answer(reader, want, &[("have", oid)], false).await;
                    assert_eq!(answer, NOTHING_IN_COMMON, "{oid}");
                }
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clones_holding_other_requests_download_only_what_moved() {
    let bridge = ViewRepo::serve(native().await).await;
    let owner = owner();
    let reader = (owner.as_str(), "private");
    bridge.native.seed_main().await;
    let native = &bridge.native;
    let large = incompressible(300 * 1024);
    let revise = async |id: &str, files: &[(&str, &[u8])]| {
        native.revise_files(("private", &owner), id, files).await;
    };
    native
        .push_files("private", &owner, &[("/large", &large)])
        .await;
    let parent = native.start_request_id(&owner, "parent", "private").await;
    revise(&parent, &[("/parent", b"parent\n")]).await;
    let child = bridge.start_stacked_on(&parent, "child").await;
    revise(&child, &[("/child", b"child\n")]).await;
    let moved = native.start_request_id(&owner, "moved", "private").await;
    revise(&moved, &[("/moved", b"one\n")]).await;

    for dir in ["whole", "cut-off"] {
        bridge.clone_ok("private", Some(&owner), dir).await;
        if dir == "cut-off" {
            let cut = ["fetch", "--quiet", "--depth=1", "origin"];
            bridge.ok(dir, Some(&owner), &cut).await;
        }
        let shallow = ["rev-parse", "--is-shallow-repository"];
        let shallow = bridge.ok(dir, None, &shallow).await;
        assert_eq!(shallow, (dir == "cut-off").to_string());
        bridge.fetch_requests(dir, Some(&owner), "private").await;
    }
    let base = bridge.main_oid(&owner, "private").await;
    let listed = bridge.listed(Some(&owner), "private").await;
    let child_tip = request_oid(&listed, "child");

    revise(&moved, &[("/moved", b"two\n")]).await;
    native
        .push_files("private", &owner, &[("/later", b"later\n")])
        .await;
    let listed = bridge.listed(Some(&owner), "private").await;
    let main = bridge.main_oid(&owner, "private").await;
    let after_restart = ViewRepo::serve(Native::of(restarted(bridge.state()))).await;
    for server in [&bridge, &after_restart] {
        for want in [&request_oid(&listed, "moved"), &main] {
            for shallow in [&[][..], &[("shallow", base.as_str())]] {
                let offered = [shallow, &[("have", child_tip.as_str())]].concat();
                let known = server.answer(reader, want, &offered, false).await;
                let acknowledged = format!("ACK {child_tip}");
                assert!(String::from_utf8_lossy(&known).contains(&acknowledged));
                let sent = server.answer(reader, want, &offered, true).await;
                assert!(sends_a_pack(&sent));
                assert!(sent.len() < 16 * 1024, "{}", sent.len());
            }
        }
    }

    for dir in ["whole", "cut-off"] {
        bridge
            .ok(dir, Some(&owner), &["fetch", "--quiet", "origin"])
            .await;
        bridge.fetch_requests(dir, Some(&owner), "private").await;
        bridge
            .ok(dir, None, &["fsck", "--strict", "--no-dangling"])
            .await;
        for (file, contents) in [("scope/moved:moved", "two"), ("origin/main:later", "later")] {
            assert_eq!(bridge.ok(dir, None, &["show", file]).await, contents);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_offered_commit_the_reader_cannot_list_now_looks_made_up() {
    let bridge = ViewRepo::serve(native().await).await;
    let (owner, member) = (owner(), member());
    let (private, public) = ((owner.as_str(), "private"), (member.as_str(), "public"));
    bridge.native.seed_main().await;
    let native = &bridge.native;
    native
        .push_files("private", &owner, &[("/hidden", b"hidden\n")])
        .await;
    let start = async |bearer: &str, name: &str, view: &str, contents: &[u8]| {
        let id = native.start_request_id(bearer, name, view).await;
        let path = format!("/{name}");
        native
            .revise_files((view, bearer), &id, &[(&path, contents)])
            .await;
        let listed = bridge.listed(Some(bearer), view).await;
        (id, request_oid(&listed, name))
    };
    let large = slabs::large(300 * 1024, 7);
    let (other_id, other) = start(&owner, "other", "private", &large).await;
    let (_, wanted) = start(&owner, "wanted", "private", b"wanted\n").await;
    let (_, shown) = start(&member, "shown", "public", b"shown\n").await;
    let (_, also_shown) = start(&member, "also-shown", "public", b"also\n").await;
    let (_, draft) = start(&owner, "draft", "public", b"draft\n").await;
    let listed = bridge.listed(Some(&member), "public").await;
    assert!(!listed.contains(&draft), "{listed}");

    let bare = ViewRepo::serve(Native::of(restarted_without_contents(bridge.state()))).await;
    let held = bare
        .answer(private, &wanted, &[("have", &other)], false)
        .await;
    assert!(sends_a_pack(&held));
    let held = bridge
        .answer(public, &shown, &[("have", &also_shown)], false)
        .await;
    assert!(sends_a_pack(&held));
    let public_main = bridge.main_oid(&member, "public").await;
    bridge
        .assert_unknown(public, &[&shown, &public_main], &[&draft, &other, &wanted])
        .await;

    native
        .revise_files(("private", &owner), &other_id, &[("/other", b"newer\n")])
        .await;
    let newer = request_oid(&bridge.listed(Some(&owner), "private").await, "other");
    bridge.assert_unknown(private, &[&wanted], &[&other]).await;
    native.submit(&owner, &other_id).await;
    native.close(&other_id).await;
    bridge.assert_unknown(private, &[&wanted], &[&newer]).await;

    native
        .set_rules(&[("/secret/**", "private"), ("/hidden", "private")])
        .await;
    let narrowed = bridge.listed(Some(&member), "public").await;
    let shown_now = request_oid(&narrowed, "shown");
    let public_main = bridge.main_oid(&member, "public").await;
    bridge
        .assert_unknown(public, &[&shown_now, &public_main], &[&shown, &also_shown])
        .await;

    native.recreate("public", SAME_RULES).await;
    let main = bridge.main_oid(&owner, "private").await;
    bridge
        .assert_unknown(private, &[&main], &[&wanted, &newer])
        .await;
}
