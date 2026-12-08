use scope_vcs::{
    ApplyRequest, MergeRequest, OBJECT_FRAMES_MAGIC, OBJECT_FRAMES_VERSION,
    OBJECT_FRAMES_VERSION_V2, ObjectId, ObjectsRequest, UPLOAD_MAGIC, UploadedObject, VcsError,
    blob_id, decode_object_frames, decode_upload, encode_object_frames, encode_upload,
};

const LIMIT: u64 = 1 << 20;
const METADATA_LIMIT: usize = 1 << 20;

fn sample() -> (Vec<u8>, Vec<u8>) {
    (b"first object\n".to_vec(), vec![0_u8; 1024])
}

fn v1(objects: &[(ObjectId, &[u8])]) -> Vec<u8> {
    encode_object_frames(OBJECT_FRAMES_VERSION, objects).unwrap()
}

#[test]
fn object_frames_round_trip_raw_bytes_with_a_fixed_header() {
    let (first, second) = sample();
    let encoded = v1(&[
        (blob_id(&first), first.as_slice()),
        (blob_id(&second), second.as_slice()),
        (blob_id(b""), b"".as_slice()),
    ]);
    assert_eq!(&encoded[..4], &OBJECT_FRAMES_MAGIC);
    assert_eq!(&encoded[4..6], &1_u16.to_le_bytes());
    assert_eq!(&encoded[6..10], &3_u32.to_le_bytes());
    assert_eq!(encoded.len(), 10 + 3 * 40 + first.len() + second.len());
    assert_eq!(
        decode_object_frames(&encoded, LIMIT).unwrap(),
        vec![
            (blob_id(&first), first),
            (blob_id(&second), second),
            (blob_id(b""), Vec::new()),
        ]
    );
    assert_eq!(decode_object_frames(&v1(&[]), LIMIT).unwrap(), Vec::new());
}

#[test]
fn v2_object_frames_compress_per_frame_and_keep_incompressible_bytes_raw() {
    let (first, second) = sample();
    let objects = [
        (blob_id(&first), first.as_slice()),
        (blob_id(&second), second.as_slice()),
    ];
    let encoded = encode_object_frames(OBJECT_FRAMES_VERSION_V2, &objects).unwrap();
    assert_eq!(&encoded[4..6], &2_u16.to_le_bytes());
    assert_eq!(encoded[50], 0, "tiny frames stay raw");
    let second_flag = 10 + 40 + 9 + first.len() + 40;
    assert_eq!(encoded[second_flag], 1, "compressible frames are zstd");
    assert!(encoded.len() < v1(&objects).len() / 4);
    assert_eq!(
        decode_object_frames(&encoded, LIMIT).unwrap(),
        vec![(blob_id(&first), first), (blob_id(&second), second)]
    );
}

#[test]
fn object_frames_enforce_a_decoded_byte_budget() {
    let (_, second) = sample();
    for version in [OBJECT_FRAMES_VERSION, OBJECT_FRAMES_VERSION_V2] {
        let encoded =
            encode_object_frames(version, &[(blob_id(&second), second.as_slice())]).unwrap();
        assert!(decode_object_frames(&encoded, 1024).is_ok());
        assert_eq!(
            decode_object_frames(&encoded, 1023),
            Err(VcsError::OutputLimitExceeded { limit: 1023 })
        );
    }
    let mut bomb = encode_object_frames(
        OBJECT_FRAMES_VERSION_V2,
        &[(blob_id(&second), second.as_slice())],
    )
    .unwrap();
    bomb[51..59].copy_from_slice(&u64::MAX.to_le_bytes());
    assert!(matches!(
        decode_object_frames(&bomb, LIMIT),
        Err(VcsError::OutputLimitExceeded { .. } | VcsError::Malformed(_))
    ));
}

#[test]
fn object_frames_reject_tampered_bytes_and_identifiers() {
    let (first, second) = sample();
    let encoded = v1(&[(blob_id(&first), first.as_slice())]);
    let mut flipped = encoded.clone();
    *flipped.last_mut().unwrap() ^= 1;
    let mut bad_flag =
        encode_object_frames(OBJECT_FRAMES_VERSION_V2, &[(blob_id(&first), &first)]).unwrap();
    bad_flag[50] = 7;
    let mut magic = encoded.clone();
    magic[0] = b'X';
    let mut version = encoded;
    version[4] = 9;
    let forged_v1 = v1(&[(ObjectId::from_bytes([7; 32]), &first)]);
    let forged_v2 = encode_object_frames(
        OBJECT_FRAMES_VERSION_V2,
        &[(ObjectId::from_bytes([7; 32]), &second)],
    )
    .unwrap();
    for (bytes, expected) in [
        (flipped, VcsError::Integrity("object frame")),
        (forged_v1, VcsError::Integrity("object frame")),
        (forged_v2, VcsError::Integrity("object frame")),
        (bad_flag, VcsError::Malformed("frame compression flag")),
        (magic, VcsError::Malformed("object frames")),
        (version, VcsError::UnsupportedVersion(9)),
    ] {
        assert_eq!(decode_object_frames(&bytes, LIMIT), Err(expected));
    }
    assert_eq!(
        encode_object_frames(99, &[]),
        Err(VcsError::UnsupportedVersion(99))
    );
    let mut forged_raw_len = Vec::from(OBJECT_FRAMES_MAGIC);
    forged_raw_len.extend_from_slice(&OBJECT_FRAMES_VERSION_V2.to_le_bytes());
    forged_raw_len.extend_from_slice(&1_u32.to_le_bytes());
    forged_raw_len.extend_from_slice(ObjectId::from_bytes([9; 32]).as_bytes());
    forged_raw_len.extend_from_slice(&10_u64.to_le_bytes());
    forged_raw_len.push(1);
    forged_raw_len.extend_from_slice(&(1_u64 << 30).to_le_bytes());
    forged_raw_len.push(0xFF);
    assert!(matches!(
        decode_object_frames(&forged_raw_len, 1 << 30),
        Err(VcsError::Compression(_))
    ));
}

#[test]
fn object_frames_enforce_strict_bounds() {
    let (first, second) = sample();
    let encoded = v1(&[
        (blob_id(&first), first.as_slice()),
        (blob_id(&second), second.as_slice()),
    ]);
    for cut in [0, 3, 9, 10, 30, 50, encoded.len() - 1] {
        assert_eq!(
            decode_object_frames(&encoded[..cut], LIMIT),
            Err(VcsError::Malformed("object frames")),
            "{cut}"
        );
    }
    let mut trailing = encoded.clone();
    trailing.push(0);
    assert_eq!(
        decode_object_frames(&trailing, LIMIT),
        Err(VcsError::Malformed("object frames"))
    );
    let mut inflated_count = encoded.clone();
    inflated_count[6..10].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(
        decode_object_frames(&inflated_count, LIMIT),
        Err(VcsError::Malformed("object frames"))
    );
    let mut inflated_len = encoded;
    inflated_len[42..50].copy_from_slice(&u64::MAX.to_le_bytes());
    assert!(decode_object_frames(&inflated_len, LIMIT).is_err());
}

fn apply_request(bytes: &[u8]) -> ApplyRequest {
    ApplyRequest {
        ticket_id: "vcs_ticket_1".to_string(),
        message: "binary upload".to_string(),
        ops: Vec::new(),
        uploaded_objects: vec![UploadedObject {
            object_id: blob_id(bytes),
            bytes: bytes.to_vec(),
        }],
    }
}

#[test]
fn binary_uploads_round_trip_apply_and_merge_requests_smaller_than_json() {
    let bytes = b"fn main() {}\n".repeat(512);
    let apply = apply_request(&bytes);
    let encoded = encode_upload(apply.clone()).unwrap();
    assert_eq!(&encoded[..4], &UPLOAD_MAGIC);
    assert!(encoded.len() * 10 < serde_json::to_vec(&apply).unwrap().len());
    assert_eq!(
        decode_upload::<ApplyRequest>(&encoded, METADATA_LIMIT, LIMIT).unwrap(),
        apply
    );
    let merge = MergeRequest {
        base_zone_seqs: Default::default(),
        request_ops: Vec::new(),
        uploaded_objects: apply.uploaded_objects,
        message: "merge".to_string(),
        expected_incarnation_id: Some("inc".to_string()),
    };
    assert_eq!(
        decode_upload::<MergeRequest>(
            &encode_upload(merge.clone()).unwrap(),
            METADATA_LIMIT,
            LIMIT
        )
        .unwrap(),
        merge
    );
}

#[test]
fn binary_uploads_reject_tampered_oversized_and_malformed_envelopes() {
    let bytes = b"fn main() {}\n".repeat(64);
    let encoded = encode_upload(apply_request(&bytes)).unwrap();
    let mut tampered = encoded.clone();
    *tampered.last_mut().unwrap() ^= 1;
    assert!(decode_upload::<ApplyRequest>(&tampered, METADATA_LIMIT, LIMIT).is_err());

    let forged = encode_upload(ApplyRequest {
        uploaded_objects: vec![UploadedObject {
            object_id: blob_id(b"private"),
            bytes: b"forged".to_vec(),
        }],
        ..apply_request(&bytes)
    })
    .unwrap();
    let inline_meta = serde_json::to_vec(&apply_request(&bytes)).unwrap();
    let mut dual_channel = Vec::from(UPLOAD_MAGIC);
    dual_channel.extend_from_slice(&1_u16.to_le_bytes());
    dual_channel.extend_from_slice(&(inline_meta.len() as u32).to_le_bytes());
    dual_channel.extend_from_slice(&inline_meta);
    dual_channel.extend_from_slice(&encode_object_frames(OBJECT_FRAMES_VERSION_V2, &[]).unwrap());
    let mut magic = encoded.clone();
    magic[3] = b'X';
    let mut version = encoded.clone();
    version[4] = 3;
    let mut metadata_len = encoded.clone();
    metadata_len[6..10].copy_from_slice(&u32::MAX.to_le_bytes());
    let mut metadata = encoded.clone();
    metadata[10] = b'[';

    for (raw, meta_limit, raw_limit, expected) in [
        (
            forged,
            METADATA_LIMIT,
            LIMIT,
            VcsError::Integrity("object frame"),
        ),
        (
            encoded.clone(),
            METADATA_LIMIT,
            16,
            VcsError::OutputLimitExceeded { limit: 16 },
        ),
        (
            encoded.clone(),
            8,
            LIMIT,
            VcsError::OutputLimitExceeded { limit: 8 },
        ),
        (
            dual_channel,
            METADATA_LIMIT,
            LIMIT,
            VcsError::Malformed("upload metadata"),
        ),
        (magic, METADATA_LIMIT, LIMIT, VcsError::Malformed("upload")),
        (
            version,
            METADATA_LIMIT,
            LIMIT,
            VcsError::UnsupportedVersion(3),
        ),
        (
            metadata_len,
            METADATA_LIMIT,
            LIMIT,
            VcsError::Malformed("upload"),
        ),
        (
            metadata,
            METADATA_LIMIT,
            LIMIT,
            VcsError::Malformed("upload metadata"),
        ),
    ] {
        assert_eq!(
            decode_upload::<ApplyRequest>(&raw, meta_limit, raw_limit),
            Err(expected)
        );
    }
    assert_eq!(
        decode_upload::<MergeRequest>(&encoded, METADATA_LIMIT, LIMIT),
        Err(VcsError::Malformed("upload metadata"))
    );
}

#[test]
fn objects_requests_carry_hex_object_ids() {
    let request = ObjectsRequest {
        object_ids: vec![blob_id(b"a")],
    };
    let json = serde_json::to_value(&request).unwrap();
    assert_eq!(json["object_ids"][0], blob_id(b"a").to_hex());
    assert_eq!(
        serde_json::from_value::<ObjectsRequest>(json).unwrap(),
        request
    );
}
