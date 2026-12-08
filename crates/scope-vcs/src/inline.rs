use crate::{
    codec::ByteWriter,
    error::{VcsError, random_bytes},
    id::ObjectId,
    keys::{NONCE_BYTES, ZoneKek, open, seal},
};

const INLINE_OBJECT_VERSION: u8 = 1;
const INLINE_OBJECT_CONTEXT: &[u8] = b"scope/vcs/inline-object/v1";

#[derive(Clone, Copy, Debug)]
pub struct Incarnation<'a> {
    pub repo_id: &'a str,
    pub incarnation_id: &'a str,
}

fn aad(kek: &ZoneKek, repo: Incarnation<'_>, object_id: &ObjectId) -> Vec<u8> {
    let mut aad = ByteWriter::with_capacity(192);
    aad.sized(INLINE_OBJECT_CONTEXT)
        .u8(INLINE_OBJECT_VERSION)
        .u32(kek.key_version())
        .sized(repo.repo_id.as_bytes())
        .sized(repo.incarnation_id.as_bytes())
        .sized(kek.zone().as_str().as_bytes())
        .object_id(object_id);
    aad.finish()
}

pub fn seal_inline_object(
    kek: &ZoneKek,
    repo: Incarnation<'_>,
    object_id: &ObjectId,
    plaintext: &[u8],
) -> Result<Vec<u8>, VcsError> {
    let nonce = random_bytes::<NONCE_BYTES>()?;
    let aad = aad(kek, repo, object_id);
    let ciphertext = seal(kek.key(), nonce, &aad, plaintext, "inline object")?;
    let mut sealed = Vec::with_capacity(1 + 4 + NONCE_BYTES + ciphertext.len());
    sealed.push(INLINE_OBJECT_VERSION);
    sealed.extend_from_slice(&kek.key_version().to_be_bytes());
    sealed.extend_from_slice(&nonce);
    sealed.extend_from_slice(&ciphertext);
    Ok(sealed)
}

pub fn open_inline_object(
    kek: &ZoneKek,
    repo: Incarnation<'_>,
    object_id: &ObjectId,
    sealed: &[u8],
) -> Result<Vec<u8>, VcsError> {
    let (&version, rest) = sealed
        .split_first()
        .ok_or(VcsError::Malformed("inline object"))?;
    if version != INLINE_OBJECT_VERSION {
        return Err(VcsError::UnsupportedVersion(u16::from(version)));
    }
    let (key_version, rest) = rest
        .split_first_chunk::<4>()
        .ok_or(VcsError::Malformed("inline object"))?;
    if u32::from_be_bytes(*key_version) != kek.key_version() {
        return Err(VcsError::Authentication("inline object"));
    }
    let (nonce, ciphertext) = rest
        .split_first_chunk::<NONCE_BYTES>()
        .ok_or(VcsError::Malformed("inline object"))?;
    open(
        kek.key(),
        *nonce,
        &aad(kek, repo, object_id),
        ciphertext,
        "inline object",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{blob_id, derive_zone_kek, keys::MasterKey};
    use scope_domain::views::ZoneId;

    fn kek(repo_id: &str, incarnation_id: &str, zone: &str) -> ZoneKek {
        derive_zone_kek(
            &MasterKey::new([9; 32], 1),
            repo_id,
            incarnation_id,
            &ZoneId::parse(zone).unwrap(),
        )
    }

    const REPO: Incarnation<'static> = Incarnation {
        repo_id: "owner/repo",
        incarnation_id: "repoi_one",
    };

    #[test]
    fn inline_objects_round_trip_without_storing_plaintext() {
        let plaintext = b"private inline blob bytes".to_vec();
        let id = blob_id(&plaintext);
        let private = kek(REPO.repo_id, REPO.incarnation_id, "private");
        let sealed = seal_inline_object(&private, REPO, &id, &plaintext).unwrap();
        assert_eq!(sealed[0], INLINE_OBJECT_VERSION);
        assert!(
            !sealed
                .windows(plaintext.len())
                .any(|window| window == plaintext)
        );
        assert_ne!(
            sealed,
            seal_inline_object(&private, REPO, &id, &plaintext).unwrap()
        );
        assert_eq!(
            open_inline_object(&private, REPO, &id, &sealed).unwrap(),
            plaintext
        );
    }

    #[test]
    fn inline_objects_are_bound_to_their_zone_repository_incarnation_and_id() {
        let plaintext = b"bound".to_vec();
        let id = blob_id(&plaintext);
        let private = kek(REPO.repo_id, REPO.incarnation_id, "private");
        let sealed = seal_inline_object(&private, REPO, &id, &plaintext).unwrap();
        let other_incarnation = Incarnation {
            incarnation_id: "repoi_two",
            ..REPO
        };
        let other_repo = Incarnation {
            repo_id: "owner/other",
            ..REPO
        };
        let public = kek(REPO.repo_id, REPO.incarnation_id, "public");
        for (kek, repo, id) in [
            (&public, REPO, id),
            (&private, other_incarnation, id),
            (&private, other_repo, id),
            (&private, REPO, blob_id(b"other")),
        ] {
            assert_eq!(
                open_inline_object(kek, repo, &id, &sealed),
                Err(VcsError::Authentication("inline object"))
            );
        }
        let mut tampered = sealed.clone();
        *tampered.last_mut().unwrap() ^= 1;
        assert!(open_inline_object(&private, REPO, &id, &tampered).is_err());
        let mut future = sealed;
        future[0] = 2;
        assert_eq!(
            open_inline_object(&private, REPO, &id, &future),
            Err(VcsError::UnsupportedVersion(2))
        );
        assert_eq!(
            open_inline_object(&private, REPO, &id, &[INLINE_OBJECT_VERSION, 1, 2]),
            Err(VcsError::Malformed("inline object"))
        );
    }
}
