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

pub fn inline_key_version(sealed: &[u8]) -> Result<u32, VcsError> {
    inline_header(sealed).map(|(version, _)| version)
}

fn inline_header(sealed: &[u8]) -> Result<(u32, &[u8]), VcsError> {
    let (&version, rest) = sealed
        .split_first()
        .ok_or(VcsError::Malformed("inline object"))?;
    if version != INLINE_OBJECT_VERSION {
        return Err(VcsError::UnsupportedVersion(u16::from(version)));
    }
    let (key_version, rest) = rest
        .split_first_chunk::<4>()
        .ok_or(VcsError::Malformed("inline object"))?;
    Ok((u32::from_be_bytes(*key_version), rest))
}

pub fn open_inline_object(
    kek: &ZoneKek,
    repo: Incarnation<'_>,
    object_id: &ObjectId,
    sealed: &[u8],
) -> Result<Vec<u8>, VcsError> {
    let (key_version, rest) = inline_header(sealed)?;
    if key_version != kek.key_version() {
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
