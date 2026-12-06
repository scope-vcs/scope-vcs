use crate::{
    error::VcsError,
    id::{FileMode, ObjectId},
};
use scope_domain::policy::ScopePath;

#[derive(Default)]
pub(crate) struct ByteWriter {
    bytes: Vec<u8>,
}

impl ByteWriter {
    pub(crate) fn with_capacity(capacity: usize) -> Self {
        Self {
            bytes: Vec::with_capacity(capacity),
        }
    }

    pub(crate) fn u8(&mut self, value: u8) -> &mut Self {
        self.bytes.push(value);
        self
    }

    pub(crate) fn u16(&mut self, value: u16) -> &mut Self {
        self.raw(&value.to_le_bytes())
    }

    pub(crate) fn u32(&mut self, value: u32) -> &mut Self {
        self.raw(&value.to_le_bytes())
    }

    pub(crate) fn u64(&mut self, value: u64) -> &mut Self {
        self.raw(&value.to_le_bytes())
    }

    pub(crate) fn i64(&mut self, value: i64) -> &mut Self {
        self.raw(&value.to_le_bytes())
    }

    pub(crate) fn raw(&mut self, value: &[u8]) -> &mut Self {
        self.bytes.extend_from_slice(value);
        self
    }

    pub(crate) fn sized(&mut self, value: &[u8]) -> &mut Self {
        self.u64(value.len() as u64).raw(value)
    }

    pub(crate) fn object_id(&mut self, id: &ObjectId) -> &mut Self {
        self.raw(id.as_bytes())
    }

    pub(crate) fn path(&mut self, path: &ScopePath) -> &mut Self {
        self.sized(path.as_str().as_bytes())
    }

    pub(crate) fn mode(&mut self, mode: FileMode) -> &mut Self {
        self.u32(mode.bits())
    }

    pub(crate) fn finish(self) -> Vec<u8> {
        self.bytes
    }
}

pub(crate) struct ByteReader<'a> {
    bytes: &'a [u8],
    what: &'static str,
}

impl<'a> ByteReader<'a> {
    pub(crate) fn new(bytes: &'a [u8], what: &'static str) -> Self {
        Self { bytes, what }
    }

    pub(crate) fn raw(&mut self, len: usize) -> Result<&'a [u8], VcsError> {
        if self.bytes.len() < len {
            return Err(VcsError::Malformed(self.what));
        }
        let (head, rest) = self.bytes.split_at(len);
        self.bytes = rest;
        Ok(head)
    }

    pub(crate) fn array<const N: usize>(&mut self) -> Result<[u8; N], VcsError> {
        let mut out = [0_u8; N];
        out.copy_from_slice(self.raw(N)?);
        Ok(out)
    }

    pub(crate) fn u8(&mut self) -> Result<u8, VcsError> {
        Ok(self.array::<1>()?[0])
    }

    pub(crate) fn u16(&mut self) -> Result<u16, VcsError> {
        self.array().map(u16::from_le_bytes)
    }

    pub(crate) fn u32(&mut self) -> Result<u32, VcsError> {
        self.array().map(u32::from_le_bytes)
    }

    pub(crate) fn u64(&mut self) -> Result<u64, VcsError> {
        self.array().map(u64::from_le_bytes)
    }

    pub(crate) fn i64(&mut self) -> Result<i64, VcsError> {
        self.array().map(i64::from_le_bytes)
    }

    pub(crate) fn sized(&mut self) -> Result<&'a [u8], VcsError> {
        let len = usize::try_from(self.u64()?).map_err(|_| VcsError::Malformed(self.what))?;
        self.raw(len)
    }

    pub(crate) fn string(&mut self) -> Result<String, VcsError> {
        let what = self.what;
        String::from_utf8(self.sized()?.to_vec()).map_err(|_| VcsError::Malformed(what))
    }

    pub(crate) fn object_id(&mut self) -> Result<ObjectId, VcsError> {
        self.array().map(ObjectId::from_bytes)
    }

    pub(crate) fn path(&mut self) -> Result<ScopePath, VcsError> {
        let raw = self.string()?;
        let path = ScopePath::parse(&raw).map_err(|_| VcsError::Malformed(self.what))?;
        if path.as_str() != raw {
            return Err(VcsError::Malformed(self.what));
        }
        Ok(path)
    }

    pub(crate) fn mode(&mut self) -> Result<FileMode, VcsError> {
        FileMode::from_bits(self.u32()?)
    }

    pub(crate) fn count(&mut self, min_item_bytes: usize) -> Result<usize, VcsError> {
        let count = usize::try_from(self.u64()?).map_err(|_| VcsError::Malformed(self.what))?;
        if count.saturating_mul(min_item_bytes) > self.bytes.len() {
            return Err(VcsError::Malformed(self.what));
        }
        Ok(count)
    }

    pub(crate) fn finish(self) -> Result<(), VcsError> {
        if self.bytes.is_empty() {
            Ok(())
        } else {
            Err(VcsError::Malformed(self.what))
        }
    }
}
