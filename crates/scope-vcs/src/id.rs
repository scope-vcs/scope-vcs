use crate::error::{VcsError, random_bytes};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

pub(crate) const BLOB_CONTEXT: &str = "scope/vcs/blob/v1";
pub(crate) const MANIFEST_CONTEXT: &str = "scope/vcs/manifest/v1";
pub(crate) const KEK_CONTEXT: &str = "scope/vcs/kek/v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HashDomain {
    Blob,
    Manifest,
}

impl HashDomain {
    pub fn context(self) -> &'static str {
        match self {
            Self::Blob => BLOB_CONTEXT,
            Self::Manifest => MANIFEST_CONTEXT,
        }
    }
}

pub fn blob_id(bytes: &[u8]) -> ObjectId {
    ObjectId::hash(HashDomain::Blob, bytes)
}

macro_rules! hex_id {
    ($name:ident, $len:literal, $label:literal) => {
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name([u8; $len]);

        impl $name {
            pub const fn from_bytes(bytes: [u8; $len]) -> Self {
                Self(bytes)
            }

            pub fn as_bytes(&self) -> &[u8; $len] {
                &self.0
            }

            pub fn to_hex(&self) -> String {
                hex::encode(self.0)
            }

            pub fn from_hex(value: &str) -> Result<Self, VcsError> {
                let mut bytes = [0_u8; $len];
                hex::decode_to_slice(value, &mut bytes).map_err(|_| VcsError::Malformed($label))?;
                Ok(Self(bytes))
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.to_hex())
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({})", stringify!($name), self.to_hex())
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(&self.to_hex())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let value = String::deserialize(deserializer)?;
                Self::from_hex(&value).map_err(serde::de::Error::custom)
            }
        }
    };
}

hex_id!(ObjectId, 32, "object id");
hex_id!(ChangeId, 16, "change id");

impl ObjectId {
    pub const LEN: usize = 32;

    pub fn hash(domain: HashDomain, payload: &[u8]) -> Self {
        Self::hash_parts(domain, &[payload])
    }

    pub fn hash_parts(domain: HashDomain, parts: &[&[u8]]) -> Self {
        let mut hasher = blake3::Hasher::new_derive_key(domain.context());
        for part in parts {
            hasher.update(part);
        }
        Self(*hasher.finalize().as_bytes())
    }
}

impl ChangeId {
    pub fn random() -> Result<Self, VcsError> {
        random_bytes().map(Self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "u32", into = "u32")]
pub enum FileMode {
    Regular,
    Executable,
    Symlink,
}

impl FileMode {
    pub const fn bits(self) -> u32 {
        match self {
            Self::Regular => 0o100644,
            Self::Executable => 0o100755,
            Self::Symlink => 0o120000,
        }
    }

    pub fn from_bits(bits: u32) -> Result<Self, VcsError> {
        match bits {
            0o100644 => Ok(Self::Regular),
            0o100755 => Ok(Self::Executable),
            0o120000 => Ok(Self::Symlink),
            _ => Err(VcsError::Malformed("file mode")),
        }
    }
}

impl TryFrom<u32> for FileMode {
    type Error = VcsError;

    fn try_from(bits: u32) -> Result<Self, Self::Error> {
        Self::from_bits(bits)
    }
}

impl From<FileMode> for u32 {
    fn from(mode: FileMode) -> Self {
        mode.bits()
    }
}
