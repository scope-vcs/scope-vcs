use super::*;
use crate::git::upload::pkt_line;
use flate2::{Compression, write::ZlibEncoder};
use sha1::{Digest as _, Sha1};
use std::io::Write as _;

const CLAIMED_BYTES: usize = 700 * 1024 * 1024;

fn deflated(content: &[u8]) -> Vec<u8> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(content).unwrap();
    encoder.finish().unwrap()
}

fn pack_claiming_a_large_file(other_files: u32, unread: &[u8]) -> Vec<u8> {
    let mut pack = b"PACK\0\0\0\x02".to_vec();
    pack.extend((other_files + 3).to_be_bytes());
    for file in 0..=other_files {
        pack.push(0x34);
        pack.extend(deflated(&file.to_be_bytes()));
    }
    let base = Sha1::digest([b"blob 4\0", 0u32.to_be_bytes().as_slice()].concat());
    let mut size = CLAIMED_BYTES;
    let mut delta = vec![4];
    while size >= 0x80 {
        delta.push((size & 0x7f) as u8 | 0x80);
        size >>= 7;
    }
    delta.extend([size as u8, 1, b'x']);
    pack.push(0x70 | delta.len() as u8);
    pack.extend(base);
    pack.extend(deflated(&delta));
    let mut size = unread.len() >> 4;
    let mut header = vec![0x30 | (unread.len() & 15) as u8];
    while size > 0 {
        *header.last_mut().unwrap() |= 0x80;
        header.push((size & 0x7f) as u8);
        size >>= 7;
    }
    pack.extend(header);
    pack.extend(deflated(unread));
    let checksum = Sha1::digest(&pack);
    pack.extend(checksum);
    pack
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_push_that_unpacks_to_a_very_large_file_is_refused_with_the_reason() {
    let bridge = ViewRepo::serve(native().await).await;
    bridge.native.seed_main().await;
    bridge.clone_ok("private", Some(&owner()), "writer").await;
    let main = bridge.remote_main("private", &owner()).await;
    let mut unread = vec![0; 4 * 1024 * 1024];
    getrandom::fill(&mut unread).unwrap();
    for (other_files, unread) in [(0, &unread[..1]), (100, &unread[..1]), (0, &unread[..])] {
        let new = "1".repeat(40);
        let command = format!("{main} {new} refs/heads/main\0report-status\n");
        let mut body = pkt_line(command.as_bytes());
        body.extend_from_slice(b"0000");
        body.extend(pack_claiming_a_large_file(other_files, unread));
        let request = Request::builder()
            .method("POST")
            .uri(format!("/git/private/{TEST_REPO_ID}/git-receive-pack"))
            .header(AUTHORIZATION, owner())
            .header("content-type", "application/x-git-receive-pack-request")
            .body(Body::from(body))
            .unwrap();
        let response = bridge.app().oneshot(request).await.unwrap();
        let answer = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
        let answer = String::from_utf8_lossy(&answer);
        let refusal = "ng refs/heads/main a file in this push unpacks to more than 512 MiB";
        assert!(answer.contains(refusal), "{other_files}: {answer}");
        assert_eq!(bridge.remote_main("private", &owner()).await, main);
    }
    let file = [("after.txt", "still open\n")];
    bridge.commit("writer", &file, "After").await;
    bridge
        .push_ok("writer", &owner(), "private", "HEAD:refs/heads/main")
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_push_that_runs_out_of_memory_once_lands_on_the_second_try() {
    let bridge = ViewRepo::serve(native().await).await;
    bridge.native.seed_main().await;
    bridge.clone_ok("private", Some(&owner()), "writer").await;
    let large = "x".repeat(24 * 1024 * 1024);
    let file = [("large.txt", large.as_str())];
    bridge.commit("writer", &file, "Large").await;
    bridge.ok("writer", None, &["rm", "-q", "large.txt"]).await;
    bridge
        .commit("writer", &[("small.txt", "small\n")], "Small")
        .await;
    bridge
        .push_ok("writer", &owner(), "private", "HEAD:refs/heads/main")
        .await;
    bridge.clone_ok("private", Some(&owner()), "reader").await;
    let small = bridge.ok("reader", None, &["show", "HEAD:small.txt"]).await;
    assert_eq!(small, "small");
    bridge
        .ok("reader", None, &["fsck", "--full", "--strict"])
        .await;
}
