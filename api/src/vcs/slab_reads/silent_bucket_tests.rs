use super::{
    tests::{REPO, stored_slab},
    *,
};
use crate::error::ErrorKind;
use axum::{Router, body::Body, response::Response};
use futures_util::{StreamExt as _, stream};
use scope_storage::{S3Backend, S3Settings};
use std::sync::atomic::{AtomicUsize, Ordering};

async fn use_bucket(state: &mut AppState, bucket: Router) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut settings = S3Settings::new(
        format!("http://{}", listener.local_addr().unwrap()),
        "bucket".into(),
        "region".into(),
        "key".into(),
        "secret".into(),
    );
    settings.force_path_style = true;
    settings.read_silence_limit = Duration::from_millis(500);
    state.object_backend = Arc::new(S3Backend::new(settings).unwrap());
    tokio::spawn(async move { axum::serve(listener, bucket).await });
}

#[tokio::test]
async fn silent_bucket_reads_are_retried_and_give_their_places_back() {
    let mut state = AppState::test_state();
    let (slab, ids, contents) = stored_slab(&state).await;
    let asked = Arc::new(AtomicUsize::new(0));
    let silent = Arc::new(AtomicUsize::new(MAX_BUCKET_READS));
    let (requests, unanswered) = (asked.clone(), silent.clone());
    let bucket = Router::new().fallback(move || {
        let turn = requests.fetch_add(1, Ordering::Relaxed);
        let answers = turn >= unanswered.load(Ordering::Relaxed);
        let contents = contents.clone();
        async move {
            if !answers {
                std::future::pending::<()>().await;
            }
            contents
        }
    });
    use_bucket(&mut state, bucket).await;
    let read = |project: usize| {
        let slab = SlabRef {
            object_key: format!("project-{project}"),
            ..slab.clone()
        };
        let (state, wanted) = (&state, vec![ids[0]]);
        async move { open_slab(state, REPO, &slab, wanted, SlabRead::Whole).await }
    };
    let expected = BTreeMap::from([(ids[0], vec![0; 256 * 1024])]);

    let everyone = futures_util::future::join_all((0..=MAX_BUCKET_READS).map(read));
    let answers = tokio::time::timeout(Duration::from_secs(20), everyone)
        .await
        .expect("silent reads kept every place");
    for answer in answers {
        assert_eq!(answer.unwrap(), expected);
    }
    assert_eq!(asked.load(Ordering::Relaxed), 2 * MAX_BUCKET_READS + 1);

    silent.store(usize::MAX, Ordering::Relaxed);
    asked.store(0, Ordering::Relaxed);
    let down = tokio::time::timeout(Duration::from_secs(20), read(MAX_BUCKET_READS + 1))
        .await
        .expect("a read from a bucket that stays silent never failed");
    assert_eq!(down.unwrap_err().kind, ErrorKind::ServiceUnavailable);
    assert_eq!(asked.load(Ordering::Relaxed), 3);
    assert_eq!(state.slab_reads.slots.available_permits(), MAX_BUCKET_READS);
}

#[tokio::test]
async fn a_slow_bucket_read_that_keeps_moving_outlives_the_silence_limit() {
    let mut state = AppState::test_state();
    let (slab, ids, contents) = stored_slab(&state).await;
    let asked = Arc::new(AtomicUsize::new(0));
    let requests = asked.clone();
    let bucket = Router::new().fallback(move || {
        requests.fetch_add(1, Ordering::Relaxed);
        let size = contents.len();
        let pieces = contents
            .chunks(size.div_ceil(8))
            .map(Bytes::copy_from_slice)
            .collect::<Vec<_>>();
        let body = stream::iter(pieces).then(|piece| async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            Ok::<_, std::convert::Infallible>(piece)
        });
        async move {
            Response::builder()
                .header("content-length", size)
                .body(Body::from_stream(body))
                .unwrap()
        }
    });
    use_bucket(&mut state, bucket).await;

    let read = open_slab(&state, REPO, &slab, vec![ids[4]], SlabRead::Whole);
    let expected = BTreeMap::from([(ids[4], vec![4; 256 * 1024])]);
    assert_eq!(read.await.unwrap(), expected);
    assert_eq!(asked.load(Ordering::Relaxed), 1);
}
