use super::{request_tips::restarted, *};
use axum::middleware::{Next, from_fn};
use std::{
    process::Output,
    sync::atomic::{AtomicUsize, Ordering},
};

const RECENT: usize = 128;
const V0: &str = "protocol.version=0";
const V2: &str = "protocol.version=2";
const LOG: &str = "/log.txt";
const SECRET: &str = "/secret/key.txt";

#[derive(Clone, Copy, Debug)]
enum Between {
    Nothing,
    Pushes(usize),
    HidingTheLog,
}

impl Native {
    async fn change(&self, path: &str) {
        static CHANGES: AtomicUsize = AtomicUsize::new(0);
        let kind = if path == LOG { "line" } else { "hidden" };
        let text = format!("{kind} {}\n", CHANGES.fetch_add(1, Ordering::SeqCst));
        let files = [(path, text.as_bytes())];
        self.push_files("private", &owner(), &files).await;
    }

    async fn list(&self, view: &str) {
        let uri = format!("/git/{view}/{TEST_REPO_ID}/info/refs?service=git-upload-pack");
        let request = Request::builder().uri(uri).header(AUTHORIZATION, owner());
        let request = request.body(Body::empty()).unwrap();
        let listed = self.app.clone().oneshot(request).await.unwrap();
        assert_eq!(listed.status(), StatusCode::OK);
    }
}

async fn clone_during(
    bridge: &ViewRepo,
    (protocol, view, dir): (&str, &'static str, &str),
    between: Between,
) -> Output {
    let listing = if protocol == V0 { 1 } else { 2 };
    let requests = Arc::new(AtomicUsize::new(0));
    let native = bridge.native.clone();
    let after_listing = from_fn(move |request: axum::extract::Request, next: Next| {
        let (requests, native) = (requests.clone(), native.clone());
        async move {
            let response = next.run(request).await;
            if requests.fetch_add(1, Ordering::SeqCst) + 1 != listing {
                return response;
            }
            match between {
                Between::Nothing => {}
                Between::Pushes(pushes) => {
                    for _ in 0..pushes {
                        native.change(LOG).await;
                        native.list(view).await;
                    }
                }
                Between::HidingTheLog => {
                    set_test_file_zones(&native.state, &[(LOG, "private")]).await;
                    native.list(view).await;
                }
            }
            response
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let app = router(bridge.native.state.clone()).layer(after_listing);
    let server = TestServer(tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    }));
    let url = format!("{origin}/git/{view}/{TEST_REPO_ID}");
    let clone = ["-c", protocol, "clone", "--quiet", &url, dir];
    let cloned = bridge.git("", Some(&owner()), &clone).await;
    drop(server);
    cloned
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clones_finish_while_main_moves() {
    let mut bridge = ViewRepo::serve(native().await).await;
    for change in 0..140 {
        bridge.native.change(LOG).await;
        if change == 130 {
            bridge.native.list("public").await;
        }
    }
    let mut broken = Vec::new();
    let cases = [
        (
            "new versions in memory",
            V0,
            "private",
            false,
            Between::Nothing,
        ),
        (
            "new versions after a restart",
            V0,
            "private",
            true,
            Between::Nothing,
        ),
        (
            "versions sharing a commit",
            V0,
            "public",
            false,
            Between::Nothing,
        ),
        (
            "shared versions after a restart",
            V0,
            "public",
            true,
            Between::Nothing,
        ),
        ("one push", V0, "private", false, Between::Pushes(1)),
        ("several pushes", V0, "public", false, Between::Pushes(3)),
        (
            "several pushes, newer Git",
            V2,
            "private",
            false,
            Between::Pushes(3),
        ),
    ];
    for (case, protocol, view, restart, between) in cases {
        for path in [LOG, SECRET, SECRET, LOG, SECRET] {
            bridge.native.change(path).await;
        }
        if restart {
            bridge = ViewRepo::serve(Native::of(restarted(bridge.state()))).await;
        }
        let newest = bridge.native.main_file(LOG).await.unwrap();
        let cloned = clone_during(&bridge, (protocol, view, "clone"), between).await;
        if !cloned.status.success() {
            broken.push(format!("{case}: {}", text(&cloned)));
            continue;
        }
        assert_eq!(
            bridge.read("clone", "log.txt").unwrap().as_bytes(),
            newest,
            "{case}"
        );
        bridge
            .ok("clone", None, &["fsck", "--full", "--strict"])
            .await;
        let count = bridge.ok("clone", None, &["rev-list", "--count", "HEAD"]);
        let count = count.await.parse::<usize>().unwrap();
        assert_eq!(count <= RECENT, protocol == V0, "{case}: {count}");
        let every = ["cat-file", "--batch-all-objects", "--batch"];
        let objects = bridge.ok("clone", None, &every).await;
        assert_eq!(objects.contains("hidden"), view == "private", "{case}");
        std::fs::remove_dir_all(bridge.dir("clone")).unwrap();
    }
    assert!(broken.is_empty(), "{}", broken.join("\n"));

    let hiding = Between::HidingTheLog;
    let refused = clone_during(&bridge, (V0, "public", "hidden"), hiding).await;
    assert!(!refused.status.success(), "{}", text(&refused));
    assert!(bridge.read("hidden", "log.txt").is_none());
}
