use scope_vcs::{
    OBJECT_FRAMES_MAGIC, OBJECT_FRAMES_VERSION, OBJECT_FRAMES_VERSION_V2, ObjectId, VcsError,
    blob_id, decode_object_frames, encode_object_frames,
};

const LIMIT: u64 = 1 << 20;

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
