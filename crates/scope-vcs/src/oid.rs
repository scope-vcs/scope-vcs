use crate::{delta::DeltaOp, id::ObjectId};
use scope_domain::views::ZoneId;
use std::collections::BTreeMap;

const MAIN_OID_CONTEXT: &str = "scope/vcs/main-oid/v1";
const REVISION_OID_CONTEXT: &str = "scope/vcs/revision-oid/v1";
const OID_BYTES: usize = 20;

struct OidHasher(blake3::Hasher);

impl OidHasher {
    fn new(context: &str) -> Self {
        Self(blake3::Hasher::new_derive_key(context))
    }

    fn bytes(&mut self, value: &[u8]) -> &mut Self {
        self.0.update(&(value.len() as u64).to_le_bytes());
        self.0.update(value);
        self
    }

    fn number(&mut self, value: u64) -> &mut Self {
        self.0.update(&value.to_le_bytes());
        self
    }

    fn finish(&self) -> String {
        hex::encode(&self.0.finalize().as_bytes()[..OID_BYTES])
    }
}

pub fn native_main_oid<'a>(
    incarnation_id: &str,
    frontiers: impl IntoIterator<Item = (&'a ZoneId, u64, Option<&'a ObjectId>)>,
) -> Option<String> {
    let mut zones = frontiers
        .into_iter()
        .filter(|(_, head_seq, _)| *head_seq > 0)
        .collect::<Vec<_>>();
    if zones.is_empty() {
        return None;
    }
    zones.sort();
    let mut hasher = OidHasher::new(MAIN_OID_CONTEXT);
    hasher
        .bytes(incarnation_id.as_bytes())
        .number(zones.len() as u64);
    for (zone, head_seq, manifest) in zones {
        hasher
            .bytes(zone.as_str().as_bytes())
            .number(head_seq)
            .bytes(manifest.map_or(&[][..], |id| &id.as_bytes()[..]));
    }
    Some(hasher.finish())
}

pub fn native_empty_main_oid(incarnation_id: &str) -> String {
    OidHasher::new(MAIN_OID_CONTEXT)
        .bytes(incarnation_id.as_bytes())
        .number(0)
        .finish()
}

pub fn native_revision_oid(
    incarnation_id: &str,
    request_id: &str,
    base_zone_seqs: &BTreeMap<ZoneId, u64>,
    ops: &[DeltaOp],
    message: &str,
) -> String {
    let mut hasher = OidHasher::new(REVISION_OID_CONTEXT);
    hasher
        .bytes(incarnation_id.as_bytes())
        .bytes(request_id.as_bytes())
        .number(base_zone_seqs.len() as u64);
    for (zone, seq) in base_zone_seqs {
        hasher.bytes(zone.as_str().as_bytes()).number(*seq);
    }
    let mut ops = ops.iter().collect::<Vec<_>>();
    ops.sort_by(|left, right| left.path().cmp(right.path()));
    hasher.number(ops.len() as u64);
    for op in ops {
        hasher.bytes(op.path().as_str().as_bytes());
        match op {
            DeltaOp::Upsert {
                mode,
                object_id,
                size_bytes,
                ..
            } => hasher
                .number(u64::from(mode.bits()))
                .bytes(object_id.as_bytes())
                .number(*size_bytes),
            DeltaOp::Delete { .. } => hasher.number(0),
        };
    }
    hasher.bytes(message.as_bytes()).finish()
}
