use crate::support::{deterministic_bytes, zone};
use scope_vcs::{MasterKey, SlabReader, SlabWriter, VcsError, blob_id, derive_zone_kek};

const TARGET_FRAME_BYTES: usize = 256 * 1024;

fn master() -> MasterKey {
    MasterKey::new([42; 32], 1)
}

#[test]
fn slab_round_trips_compressible_and_incompressible_frames() {
    let kek = derive_zone_kek(&master(), "repo-1", "inc-1", &zone("public"));
    let mut writer = SlabWriter::new(&kek).unwrap();
    let text = b"fn main() { println!(\"hello\"); }\n".repeat(10_000);
    let noise = deterministic_bytes(TARGET_FRAME_BYTES + 10, 9);
    let small = b"small object".to_vec();
    let objects = [&text, &noise, &small];
    for object in objects {
        assert!(writer.append(blob_id(object), object).unwrap());
    }
    assert!(!writer.append(blob_id(&small), &small).unwrap());
    let sealed = writer.seal().unwrap();
    assert_eq!(&sealed.bytes[..8], b"SVCSLAB1");
    assert_eq!(&sealed.bytes[sealed.bytes.len() - 8..], b"SVCSEND1");

    let reader = SlabReader::open(sealed.bytes.as_slice(), &kek).unwrap();
    assert_eq!(reader.slab_id(), sealed.slab_id);
    assert!(sealed.bytes.len() < text.len() / 4 + noise.len() + 1024);
    for object in objects {
        let bytes = reader.read_object(&blob_id(object)).unwrap().unwrap();
        assert_eq!(&bytes, object);
    }
    assert_eq!(reader.read_object(&blob_id(b"missing")).unwrap(), None);
}

#[test]
fn incompressible_data_does_not_grow_the_slab() {
    let kek = derive_zone_kek(&master(), "repo-1", "inc-1", &zone("public"));
    let noise = deterministic_bytes(TARGET_FRAME_BYTES * 3, 10);
    let mut writer = SlabWriter::new(&kek).unwrap();
    writer.append(blob_id(&noise), &noise).unwrap();
    let sealed = writer.seal().unwrap();
    assert!(sealed.bytes.len() < noise.len() + 512);
}

#[test]
fn reading_many_objects_returns_only_present_ones() {
    let kek = derive_zone_kek(&master(), "repo-1", "inc-1", &zone("public"));
    let mut writer = SlabWriter::new(&kek).unwrap();
    let mut blobs = (0..50_u8)
        .map(|seed| format!("small object {seed}").into_bytes())
        .collect::<Vec<_>>();
    blobs.extend((0..3).map(|seed| deterministic_bytes(TARGET_FRAME_BYTES / 2 + 1, seed)));
    for blob in &blobs {
        writer.append(blob_id(blob), blob).unwrap();
    }
    let sealed = writer.seal().unwrap();
    let reader = SlabReader::open(sealed.bytes.as_slice(), &kek).unwrap();
    let mut ids = blobs.iter().map(|blob| blob_id(blob)).collect::<Vec<_>>();
    ids.push(blob_id(b"missing"));
    let objects = reader.read_objects(&ids).unwrap();
    assert_eq!(objects.len(), blobs.len());
    for blob in &blobs {
        assert_eq!(&objects[&blob_id(blob)], blob);
    }
}

#[test]
fn another_zones_kek_cannot_open_the_slab() {
    let public = derive_zone_kek(&master(), "repo-1", "inc-1", &zone("public"));
    let private = derive_zone_kek(&master(), "repo-1", "inc-1", &zone("private"));
    let other_repo = derive_zone_kek(&master(), "repo-2", "inc-1", &zone("public"));
    let recreated = derive_zone_kek(&master(), "repo-1", "inc-2", &zone("private"));
    let rotated = derive_zone_kek(
        &MasterKey::new([42; 32], 2),
        "repo-1",
        "inc-1",
        &zone("public"),
    );
    let mut writer = SlabWriter::new(&private).unwrap();
    writer.append(blob_id(b"secret"), b"secret").unwrap();
    let sealed = writer.seal().unwrap();
    let bytes = sealed.bytes.as_slice();
    for wrong in [&public, &other_repo, &recreated] {
        assert_eq!(
            SlabReader::open(bytes, wrong).err(),
            Some(VcsError::Authentication("slab key"))
        );
    }
    assert_eq!(
        SlabReader::open(bytes, &rotated).err(),
        Some(VcsError::Authentication("slab key version"))
    );
    assert!(SlabReader::open(bytes, &private).is_ok());
}

#[test]
fn tampering_with_frames_index_or_footer_is_detected() {
    let kek = derive_zone_kek(&master(), "repo-1", "inc-1", &zone("public"));
    let mut writer = SlabWriter::new(&kek).unwrap();
    let payload = b"payload bytes".repeat(100);
    writer.append(blob_id(&payload), &payload).unwrap();
    let sealed = writer.seal().unwrap();

    let mut frame_tampered = sealed.bytes.clone();
    frame_tampered[100] ^= 1;
    let reader = SlabReader::open(frame_tampered.as_slice(), &kek).unwrap();
    assert_eq!(
        reader.read_object(&blob_id(&payload)).err(),
        Some(VcsError::Authentication("slab frame"))
    );

    let mut index_tampered = sealed.bytes.clone();
    let index_byte = index_tampered.len() - 30;
    index_tampered[index_byte] ^= 1;
    assert_eq!(
        SlabReader::open(index_tampered.as_slice(), &kek).err(),
        Some(VcsError::Authentication("slab index"))
    );

    let mut footer_tampered = sealed.bytes.clone();
    let count_byte = footer_tampered.len() - 12;
    footer_tampered[count_byte] ^= 1;
    assert!(SlabReader::open(footer_tampered.as_slice(), &kek).is_err());

    let mut header_tampered = sealed.bytes;
    header_tampered[12] ^= 1;
    assert_eq!(
        SlabReader::open(header_tampered.as_slice(), &kek).err(),
        Some(VcsError::Authentication("slab key"))
    );
}

#[test]
fn slab_writer_reports_when_it_reaches_the_target_size() {
    let kek = derive_zone_kek(&master(), "repo-1", "inc-1", &zone("public"));
    let mut writer = SlabWriter::new(&kek).unwrap();
    assert!(!writer.should_seal());
    let block = deterministic_bytes(1024 * 1024, 11);
    for seed in 0..17_u8 {
        let mut object = block.clone();
        object[0] = seed;
        writer.append(blob_id(&object), &object).unwrap();
    }
    assert!(writer.should_seal());
}

#[test]
fn zero_length_objects_after_a_flushed_frame_or_alone_round_trip() {
    let kek = derive_zone_kek(&master(), "repo-1", "inc-1", &zone("public"));
    let empty_id = blob_id(b"");

    let mut only_empty = SlabWriter::new(&kek).unwrap();
    only_empty.append(empty_id, b"").unwrap();
    let sealed_empty = only_empty.seal().unwrap();
    let reader = SlabReader::open(sealed_empty.bytes.as_slice(), &kek).unwrap();
    assert_eq!(reader.read_object(&empty_id).unwrap(), Some(Vec::new()));

    let big = vec![0_u8; 270 * 1024];
    let big_id = blob_id(&big);
    let mut mixed = SlabWriter::new(&kek).unwrap();
    mixed.append(big_id, &big).unwrap();
    mixed.append(empty_id, b"").unwrap();
    let sealed_mixed = mixed.seal().unwrap();
    let reader = SlabReader::open(sealed_mixed.bytes.as_slice(), &kek).unwrap();
    let read = reader.read_objects(&[big_id, empty_id]).unwrap();
    assert_eq!(read[&big_id], big);
    assert_eq!(read[&empty_id], Vec::<u8>::new());
}
