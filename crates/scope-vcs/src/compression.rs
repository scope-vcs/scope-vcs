use crate::error::VcsError;
use std::io::Read as _;

pub(crate) const ZSTD_LEVEL: i32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FrameEncoding {
    Raw,
    Zstd,
}

impl FrameEncoding {
    pub(crate) fn flag(self) -> u8 {
        match self {
            Self::Raw => 0,
            Self::Zstd => 1,
        }
    }

    pub(crate) fn from_flag(flag: u8) -> Result<Self, VcsError> {
        match flag {
            0 => Ok(Self::Raw),
            1 => Ok(Self::Zstd),
            _ => Err(VcsError::Malformed("frame compression flag")),
        }
    }
}

pub(crate) fn new_compressor() -> Result<zstd::bulk::Compressor<'static>, VcsError> {
    zstd::bulk::Compressor::new(ZSTD_LEVEL)
        .map_err(|error| VcsError::Compression(error.to_string()))
}

pub(crate) fn compress_with(
    compressor: &mut zstd::bulk::Compressor<'_>,
    raw: &[u8],
) -> Result<Vec<u8>, VcsError> {
    compressor
        .compress(raw)
        .map_err(|error| VcsError::Compression(error.to_string()))
}

pub(crate) fn compress_or_raw(raw: &[u8]) -> Result<(FrameEncoding, Vec<u8>), VcsError> {
    let compressed = compress(raw)?;
    if compressed.len() >= raw.len() {
        Ok((FrameEncoding::Raw, raw.to_vec()))
    } else {
        Ok((FrameEncoding::Zstd, compressed))
    }
}

pub(crate) fn compress(raw: &[u8]) -> Result<Vec<u8>, VcsError> {
    zstd::bulk::compress(raw, ZSTD_LEVEL).map_err(|error| VcsError::Compression(error.to_string()))
}

pub(crate) fn decompress(stored: &[u8], raw_len: usize) -> Result<Vec<u8>, VcsError> {
    if stored.is_empty() {
        return Err(VcsError::Compression("empty zstd frame".to_string()));
    }
    let mut decoder = zstd::stream::Decoder::new(stored)
        .map_err(|error| VcsError::Compression(error.to_string()))?;
    let initial_cap = raw_len.min(stored.len().saturating_mul(16).max(4096));
    let mut raw = Vec::with_capacity(initial_cap);
    decoder
        .by_ref()
        .take((raw_len as u64).saturating_add(1))
        .read_to_end(&mut raw)
        .map_err(|error| VcsError::Compression(error.to_string()))?;
    if raw.len() != raw_len {
        return Err(VcsError::Integrity("decompressed length"));
    }
    Ok(raw)
}

pub(crate) fn decode(
    encoding: FrameEncoding,
    stored: &[u8],
    raw_len: usize,
) -> Result<Vec<u8>, VcsError> {
    match encoding {
        FrameEncoding::Raw if stored.len() == raw_len => Ok(stored.to_vec()),
        FrameEncoding::Raw => Err(VcsError::Integrity("raw frame length")),
        FrameEncoding::Zstd => decompress(stored, raw_len),
    }
}

pub(crate) fn pack(raw: &[u8]) -> Result<Vec<u8>, VcsError> {
    let (encoding, stored) = compress_or_raw(raw)?;
    let mut packed = Vec::with_capacity(stored.len() + 9);
    packed.push(encoding.flag());
    packed.extend_from_slice(&(raw.len() as u64).to_le_bytes());
    packed.extend_from_slice(&stored);
    Ok(packed)
}

pub(crate) fn unpack(packed: &[u8]) -> Result<Vec<u8>, VcsError> {
    let malformed = || VcsError::Malformed("packed payload");
    let (&flag, rest) = packed.split_first().ok_or_else(malformed)?;
    let (len, stored) = rest.split_at_checked(8).ok_or_else(malformed)?;
    let mut len_bytes = [0_u8; 8];
    len_bytes.copy_from_slice(len);
    let raw_len = usize::try_from(u64::from_le_bytes(len_bytes)).map_err(|_| malformed())?;
    decode(FrameEncoding::from_flag(flag)?, stored, raw_len)
}
