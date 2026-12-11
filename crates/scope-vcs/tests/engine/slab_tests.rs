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
    let mislabeled = blob_id(b"different bytes");
    writer.append(mislabeled, &payload).unwrap();
    let sealed = writer.seal().unwrap();
    let reader = SlabReader::open(&sealed.bytes, &kek).unwrap();
    assert_eq!(
        reader.read_objects(&[blob_id(&payload), mislabeled]).err(),
        Some(VcsError::Integrity("slab blob"))
    );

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
