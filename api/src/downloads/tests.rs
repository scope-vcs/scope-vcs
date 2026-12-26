use super::*;
use futures_util::StreamExt as _;
use tokio::task::JoinHandle;

const SLOT_BYTES: usize = BLOCKS_PER_SLOT * BLOCK_BYTES;

const LIMITS: GitTransferLimits = GitTransferLimits {
    idle: Duration::from_secs(60),
    pack_processing: Duration::from_secs(60),
    total: Duration::from_secs(60),
};

fn downloads(started: usize, being_written: usize, limits: GitTransferLimits) -> Downloads {
    let slots = DownloadSlots {
        started,
        being_written,
    };
    Downloads::new(slots, Duration::from_millis(100), limits)
}

fn client(name: &str) -> DownloadClient {
    DownloadClient::User(name.to_string())
}

fn contents(bytes: usize) -> Vec<u8> {
    let repeated: Vec<u8> = (0..125_003_u64)
        .flat_map(|n| (n * n).to_le_bytes())
        .collect();
    repeated.into_iter().cycle().take(bytes).collect()
}

fn write_all(writer: DownloadWriter, bytes: Vec<u8>) -> JoinHandle<io::Result<()>> {
    tokio::task::spawn_blocking(move || {
        bytes
            .chunks(60_001)
            .try_for_each(|part| writer.write(part))?;
        writer.finish(Ok(()));
        Ok(())
    })
}

async fn read_all(mut unsent: ReceiverStream<io::Result<Bytes>>) -> (Vec<u8>, Option<io::Error>) {
    let mut received = Vec::new();
    while let Some(chunk) = unsent.next().await {
        match chunk {
            Ok(chunk) => received.extend_from_slice(&chunk),
            Err(error) => return (received, Some(error)),
        }
    }
    (received, None)
}

async fn all_slots_free(downloads: &Downloads, slots: usize) {
    let freed = async {
        while downloads.free_slots() < slots {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(20), freed)
        .await
        .expect("a finished download kept its slots");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unread_download_is_written_out_in_full_and_read_back_in_order() {
    let folder = tempfile::tempdir().unwrap();
    let downloads = downloads(1, 1, LIMITS);
    let download = downloads.admit(client("slow")).await.unwrap();
    let (writer, unsent) = download.open(folder.path());
    let sent = contents(SLOT_BYTES + 16 * BLOCK_BYTES);
    write_all(writer, sent.clone()).await.unwrap().unwrap();
    assert_eq!(downloads.free_slots(), 0);
    assert!(downloads.admit(client("other")).await.is_err());
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 0);
    let (received, error) = read_all(unsent).await;
    assert!(error.is_none() && received == sent, "reordered or cut");
    all_slots_free(&downloads, 2).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_client_finishes_a_download_several_times_bigger_than_its_room() {
    let folder = tempfile::tempdir().unwrap();
    let downloads = downloads(4, 2, LIMITS);
    let download = downloads.admit(client("slow")).await.unwrap();
    let (writer, unsent) = download.open(folder.path());
    let sent = contents(6 * SLOT_BYTES);
    let writing = write_all(writer, sent.clone());
    while downloads.free_slots() > 4 {
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !writing.is_finished(),
        "the download took more than its room"
    );

    let download = downloads.admit(client("other")).await.unwrap();
    let (writer, others) = download.open(folder.path());
    let other = contents(SLOT_BYTES + BLOCK_BYTES);
    write_all(writer, other.clone()).await.unwrap().unwrap();
    assert!(read_all(others).await.0 == other);

    let (received, error) = read_all(unsent).await;
    assert!(error.is_none() && received == sent, "reordered or cut");
    writing.await.unwrap().unwrap();
    all_slots_free(&downloads, 8).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_client_cannot_take_the_slots_kept_for_the_others() {
    let limits = GitTransferLimits {
        idle: Duration::from_millis(500),
        ..LIMITS
    };
    for (started, being_written) in [(4, 8), (8, 4)] {
        let downloads = downloads(started, being_written, limits);
        let mut held = Vec::new();
        for name in ["busy", "busy", "busy", "other"] {
            held.push(downloads.admit(client(name)).await.unwrap());
        }
        held.remove(0);
        held.push(downloads.admit(client("busy")).await.unwrap());
        assert!(downloads.admit(client("busy")).await.is_err());
        held.pop();
        drop(downloads.admit(client("busy")).await.unwrap());
        drop(held);
        all_slots_free(&downloads, 2 * started).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_with_many_downloads_waits_for_its_turn_instead_of_being_refused() {
    let downloads = downloads(8, 2, LIMITS);
    let first = downloads.admit(client("busy")).await.unwrap();
    let second = downloads.admit(client("busy")).await.unwrap();
    let much_later_than_admission = async {
        tokio::time::sleep(5 * downloads.wait).await;
        drop(first);
    };
    let (third, ()) = tokio::join!(downloads.admit(client("busy")), much_later_than_admission);
    assert!(third.is_ok());
    drop(second);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn downloads_that_end_exactly_on_a_boundary_arrive_whole() {
    let folder = tempfile::tempdir().unwrap();
    let downloads = downloads(1, 1, LIMITS);
    let room = 2 * SLOT_BYTES;
    for bytes in [
        0,
        BLOCK_BYTES,
        MEMORY_BYTES,
        SLOT_BYTES,
        room,
        room + MEMORY_BYTES,
    ] {
        for read_while_written in [true, false] {
            let download = downloads.admit(client("exact")).await.unwrap();
            let (writer, unsent) = download.open(folder.path());
            let sent = contents(bytes);
            let writing = tokio::task::spawn_blocking({
                let sent = sent.clone();
                move || {
                    sent.chunks(BLOCK_BYTES)
                        .try_for_each(|part| writer.write(part))?;
                    writer.finish(Ok(()));
                    io::Result::Ok(())
                }
            });
            if !read_while_written {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let (received, error) = read_all(unsent).await;
            assert!(error.is_none() && received == sent, "{bytes} bytes changed");
            writing.await.unwrap().unwrap();
            all_slots_free(&downloads, 2).await;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_download_is_sent_at_the_clients_pace_when_the_disk_cannot_store_it() {
    let folder = tempfile::tempdir().unwrap();
    let downloads = downloads(1, 1, LIMITS);
    let download = downloads.admit(client("slow")).await.unwrap();
    let unwritable = folder.path().join("file");
    std::fs::write(&unwritable, b"").unwrap();
    let (writer, unsent) = download.open(&unwritable);
    let sent = contents(64 * BLOCK_BYTES);
    let writing = write_all(writer, sent.clone());
    let (received, error) = read_all(unsent).await;
    assert!(error.is_none() && received == sent, "reordered or cut");
    writing.await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_download_survives_a_disk_that_stops_taking_data_inside_a_block() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("stored");
    let downloads = downloads(1, 1, LIMITS);
    let download = downloads.admit(client("slow")).await.unwrap();
    let (writer, unsent) = download.open(folder.path());
    writer.unsent.pending().disk.file = Some(Arc::new(
        File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap(),
    ));
    let sent = contents(64 * BLOCK_BYTES);
    let (before, after) = sent.split_at(20 * 60_001);
    for part in before.chunks(60_001) {
        writer.write(part).unwrap();
    }
    writer.unsent.pending().disk.file = Some(Arc::new(File::open(&path).unwrap()));
    let writing = write_all(writer, after.to_vec());
    let (received, error) = read_all(unsent).await;
    assert!(error.is_none() && received == sent, "reordered or cut");
    writing.await.unwrap().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_that_leaves_or_stops_reading_gives_its_slot_back() {
    let folder = tempfile::tempdir().unwrap();
    let limits = GitTransferLimits {
        idle: Duration::from_millis(50),
        ..LIMITS
    };
    let downloads = downloads(1, 1, limits);
    for (bytes, stored) in [(8 * BLOCK_BYTES, true), (3 * SLOT_BYTES, false)] {
        let download = downloads.admit(client("stopped")).await.unwrap();
        let (writer, unsent) = download.open(folder.path());
        let written = write_all(writer, contents(bytes)).await.unwrap();
        assert_eq!(written.is_ok(), stored);
        all_slots_free(&downloads, 2).await;
        let (received, error) = read_all(unsent).await;
        assert!(received.len() < bytes);
        assert_eq!(error.unwrap().kind(), io::ErrorKind::TimedOut);
    }

    let download = downloads.admit(client("left")).await.unwrap();
    let (writer, unsent) = download.open(folder.path());
    drop(unsent);
    let written = write_all(writer, contents(3 * SLOT_BYTES)).await.unwrap();
    assert_eq!(written.unwrap_err().kind(), io::ErrorKind::BrokenPipe);
    all_slots_free(&downloads, 2).await;
}
