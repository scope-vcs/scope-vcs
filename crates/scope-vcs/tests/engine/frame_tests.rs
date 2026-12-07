use scope_vcs::{
    OBJECT_FRAMES_MAGIC, ObjectId, ObjectsRequest, VcsError, blob_id, decode_object_frames,
    encode_object_frames,
};

fn sample() -> (Vec<u8>, Vec<u8>) {
    (b"first object\n".to_vec(), vec![0_u8; 1024])
}

#[test]
fn object_frames_round_trip_raw_bytes_with_a_fixed_header() {
    let (first, second) = sample();
    let encoded = encode_object_frames(&[
        (blob_id(&first), first.as_slice()),
        (blob_id(&second), second.as_slice()),
        (blob_id(b""), b"".as_slice()),
    ]);
    assert_eq!(&encoded[..4], &OBJECT_FRAMES_MAGIC);
    assert_eq!(&encoded[4..6], &1_u16.to_le_bytes());
    assert_eq!(&encoded[6..10], &3_u32.to_le_bytes());
    assert_eq!(encoded.len(), 10 + 3 * 40 + first.len() + second.len());
    assert_eq!(
        decode_object_frames(&encoded).unwrap(),
        vec![
            (blob_id(&first), first),
            (blob_id(&second), second),
            (blob_id(b""), Vec::new()),
        ]
    );
    assert_eq!(
        decode_object_frames(&encode_object_frames(&[])).unwrap(),
        Vec::new()
    );
}

#[test]
fn object_frames_reject_tampered_bytes_and_identifiers() {
    let (first, _) = sample();
    let encoded = encode_object_frames(&[(blob_id(&first), first.as_slice())]);
    let mut flipped = encoded.clone();
    *flipped.last_mut().unwrap() ^= 1;
    assert_eq!(
        decode_object_frames(&flipped),
        Err(VcsError::Integrity("object frame"))
    );
    let forged = encode_object_frames(&[(ObjectId::from_bytes([7; 32]), first.as_slice())]);
    assert_eq!(
        decode_object_frames(&forged),
        Err(VcsError::Integrity("object frame"))
    );
    let mut magic = encoded.clone();
    magic[0] = b'X';
    assert_eq!(
        decode_object_frames(&magic),
        Err(VcsError::Malformed("object frames"))
    );
    let mut version = encoded;
    version[4] = 9;
    assert_eq!(
        decode_object_frames(&version),
        Err(VcsError::UnsupportedVersion(9))
    );
}

#[test]
fn object_frames_enforce_strict_bounds() {
    let (first, second) = sample();
    let encoded = encode_object_frames(&[
        (blob_id(&first), first.as_slice()),
        (blob_id(&second), second.as_slice()),
    ]);
    for cut in [0, 3, 9, 10, 30, 50, encoded.len() - 1] {
        assert_eq!(
            decode_object_frames(&encoded[..cut]),
            Err(VcsError::Malformed("object frames")),
            "{cut}"
        );
    }
    let mut trailing = encoded.clone();
    trailing.push(0);
    assert_eq!(
        decode_object_frames(&trailing),
        Err(VcsError::Malformed("object frames"))
    );
    let mut inflated_count = encoded.clone();
    inflated_count[6..10].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(
        decode_object_frames(&inflated_count),
        Err(VcsError::Malformed("object frames"))
    );
    let mut inflated_len = encoded;
    inflated_len[42..50].copy_from_slice(&u64::MAX.to_le_bytes());
    assert!(decode_object_frames(&inflated_len).is_err());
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
