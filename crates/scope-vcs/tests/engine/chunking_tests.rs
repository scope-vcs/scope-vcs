use crate::support::deterministic_bytes;
use scope_vcs::{
    BlobLayout, CHUNK_MAX_BYTES, CHUNK_MIN_BYTES, CHUNK_THRESHOLD_BYTES, ChangeId, ChunkManifest,
    FileMode, HashDomain, ObjectId, VcsError,
    chunking::{chunk_boundaries, chunk_id, whole_blob_id},
    prepare_blob,
};
use std::collections::{BTreeSet, HashMap};

#[test]
fn object_ids_round_trip_through_hex_and_serde() {
    let id = ObjectId::hash(HashDomain::Blob, b"hello");
    assert_eq!(ObjectId::from_hex(&id.to_hex()).unwrap(), id);
    let json = serde_json::to_string(&id).unwrap();
    assert_eq!(json, format!("\"{}\"", id.to_hex()));
    assert_eq!(serde_json::from_str::<ObjectId>(&json).unwrap(), id);
    assert!(ObjectId::from_hex("zz").is_err());
    let change = ChangeId::from_bytes([3; 16]);
    assert_eq!(ChangeId::from_hex(&change.to_hex()).unwrap(), change);
}

#[test]
fn hash_domains_separate_identical_payloads() {
    let domains = [
        HashDomain::Blob,
        HashDomain::Chunk,
        HashDomain::Manifest,
        HashDomain::Shard,
        HashDomain::Delta,
    ];
    let ids = domains
        .iter()
        .map(|domain| ObjectId::hash(*domain, b"same payload"))
        .collect::<BTreeSet<_>>();
    assert_eq!(ids.len(), domains.len());
    assert_eq!(HashDomain::Blob.context(), "scope/vcs/blob/v1");
    assert_eq!(HashDomain::Delta.context(), "scope/vcs/delta/v1");
}

#[test]
fn file_modes_use_git_compatible_bits() {
    for mode in [FileMode::Regular, FileMode::Executable, FileMode::Symlink] {
        assert_eq!(FileMode::from_bits(mode.bits()).unwrap(), mode);
    }
    assert_eq!(FileMode::Executable.bits(), 0o100755);
    assert_eq!(serde_json::to_string(&FileMode::Symlink).unwrap(), "40960");
    assert!(FileMode::from_bits(0o040000).is_err());
}

#[test]
fn blobs_below_threshold_are_stored_whole() {
    let data = deterministic_bytes(CHUNK_THRESHOLD_BYTES - 1, 1);
    let blob = prepare_blob(&data);
    assert_eq!(blob.layout, BlobLayout::Whole);
    assert_eq!(blob.id, whole_blob_id(&data));
    assert_eq!(blob.size_bytes, data.len() as u64);
    assert!(blob.chunk_payloads(&data).is_empty());
}

#[test]
fn large_blobs_split_within_bounds_and_reassemble() {
    let data = deterministic_bytes(5 * 1024 * 1024 + 123, 2);
    let ranges = chunk_boundaries(&data);
    assert!(ranges.len() > 4);
    assert_eq!(ranges.first().unwrap().start, 0);
    assert_eq!(ranges.last().unwrap().end, data.len());
    for pair in ranges.windows(2) {
        assert_eq!(pair[0].end, pair[1].start);
    }
    for range in &ranges[..ranges.len() - 1] {
        assert!(range.len() >= CHUNK_MIN_BYTES && range.len() <= CHUNK_MAX_BYTES);
    }

    let blob = prepare_blob(&data);
    let BlobLayout::Chunked { manifest, .. } = &blob.layout else {
        panic!("large blob must be chunked");
    };
    assert_eq!(blob.id, manifest.blob_id());
    let store = blob
        .chunk_payloads(&data)
        .into_iter()
        .map(|(id, bytes)| (id, bytes.to_vec()))
        .collect::<HashMap<_, _>>();
    let rebuilt = manifest
        .reassemble(|id| store.get(id).cloned().ok_or(VcsError::MissingObject(*id)))
        .unwrap();
    assert_eq!(rebuilt, data);

    let decoded = ChunkManifest::decode_canonical(&manifest.encode_canonical()).unwrap();
    assert_eq!(&decoded, manifest);
}

#[test]
fn chunking_is_deterministic_and_resynchronizes_after_an_insert() {
    let data = deterministic_bytes(4 * 1024 * 1024, 3);
    assert_eq!(prepare_blob(&data), prepare_blob(&data));
    let mut edited = b"inserted prefix bytes".to_vec();
    edited.extend_from_slice(&data);
    let original = chunk_boundaries(&data)
        .into_iter()
        .map(|range| chunk_id(&data[range]))
        .collect::<BTreeSet<_>>();
    let shifted = chunk_boundaries(&edited)
        .into_iter()
        .map(|range| chunk_id(&edited[range]))
        .collect::<BTreeSet<_>>();
    let shared = original.intersection(&shifted).count();
    assert!(
        shared + 2 >= original.len(),
        "shared {shared} of {}",
        original.len()
    );
}

#[test]
fn reassembly_rejects_tampered_chunks() {
    let data = deterministic_bytes(CHUNK_THRESHOLD_BYTES * 2, 4);
    let blob = prepare_blob(&data);
    let BlobLayout::Chunked { manifest, .. } = &blob.layout else {
        panic!("blob must be chunked");
    };
    let result = manifest.reassemble(|_| Ok(vec![0; manifest.chunks[0].bytes as usize]));
    assert_eq!(result, Err(VcsError::Integrity("chunk")));
}

#[test]
fn whole_and_chunked_ids_never_collide_on_manifest_bytes() {
    let data = deterministic_bytes(CHUNK_THRESHOLD_BYTES, 5);
    let blob = prepare_blob(&data);
    let BlobLayout::Chunked { manifest, .. } = &blob.layout else {
        panic!("blob must be chunked");
    };
    assert_ne!(whole_blob_id(&manifest.encode_canonical()), blob.id);
}
