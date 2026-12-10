use super::*;
use crate::MemoryBackend;

async fn read_bounded(
    store: &dyn ObjectStore,
    key: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, ObjectStoreError> {
    let mut bytes = Vec::new();
    store.read_to(key, max_bytes as u64, &mut bytes).await?;
    Ok(bytes)
}

fn store() -> (Arc<MemoryBackend>, EncryptedObjectStore) {
    let backend = Arc::new(MemoryBackend::default());
    let store = EncryptedObjectStore::new(
        backend.clone(),
        EncryptionKey::new("primary", [7_u8; 32]).unwrap(),
    );
    (backend, store)
}

#[tokio::test]
async fn objects_round_trip_across_frames_without_storing_plaintext() {
    let (backend, store) = store();
    for plaintext in [
        Vec::new(),
        b"private source".to_vec(),
        vec![42; OBJECT_FRAME_BYTES * 2],
        vec![42; OBJECT_FRAME_BYTES * 2 + 17],
    ] {
        store.put("object", plaintext.clone()).await.unwrap();
        let stored = backend.object("object").unwrap();
        assert!(!stored.windows(14).any(|window| window == b"private source"));
        assert_eq!(
            read_bounded(&store, "object", usize::MAX).await.unwrap(),
            plaintext
        );
    }
}

#[tokio::test]
async fn tampered_or_moved_objects_fail_verification() {
    let (backend, store) = store();
    store.put("source", b"content".to_vec()).await.unwrap();
    let stored = backend.object("source").unwrap();

    backend.put("moved", stored.clone()).await.unwrap();
    let moved = read_bounded(&store, "moved", 1024).await.unwrap_err();
    assert_eq!(moved.kind, ObjectStoreErrorKind::Integrity);

    let mut damaged = stored.to_vec();
    *damaged.last_mut().unwrap() ^= 1;
    backend.put("source", Bytes::from(damaged)).await.unwrap();
    let damaged = read_bounded(&store, "source", 1024).await.unwrap_err();
    assert_eq!(damaged.kind, ObjectStoreErrorKind::Integrity);

    let mut extended = stored.to_vec();
    extended.push(0);
    backend.put("source", Bytes::from(extended)).await.unwrap();
    let extended = read_bounded(&store, "source", 1024).await.unwrap_err();
    assert_eq!(extended.kind, ObjectStoreErrorKind::Integrity);
}
