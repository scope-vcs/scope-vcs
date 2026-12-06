import { deriveKey } from './blake3.mjs';

export const BLOB_CONTEXT = 'scope/vcs/blob/v1';
export const CHUNK_CONTEXT = 'scope/vcs/chunk/v1';
export const MANIFEST_CONTEXT = 'scope/vcs/manifest/v1';
export const CHUNK_THRESHOLD_BYTES = 256 * 1024;
export const CHUNK_MIN_BYTES = 64 * 1024;
export const CHUNK_AVG_BYTES = 256 * 1024;
export const CHUNK_MAX_BYTES = 1024 * 1024;
export const INLINE_UPLOAD_LIMIT_BYTES = 262_144;
export const FILE_MODE = Object.freeze({ regular: 0o100644, executable: 0o100755, symlink: 0o120000 });

const WHOLE_BLOB_TAG = Buffer.from([0]);
const CHUNKED_BLOB_TAG = Buffer.from([1]);
const CHUNKER_VERSION = 1;
const STRICT_HIGH_MASK = 0xfffff000;
const RELAXED_HIGH_MASK = 0xffff0000;
const MASK64 = (1n << 64n) - 1n;

const [GEAR_HIGH, GEAR_LOW] = (() => {
  const high = new Uint32Array(256);
  const low = new Uint32Array(256);
  let state = 0x5343_4f50_4556_4353n;
  for (let index = 0; index < 256; index += 1) {
    state = (state + 0x9e37_79b9_7f4a_7c15n) & MASK64;
    let mixed = state;
    mixed = ((mixed ^ (mixed >> 30n)) * 0xbf58_476d_1ce4_e5b9n) & MASK64;
    mixed = ((mixed ^ (mixed >> 27n)) * 0x94d0_49bb_1331_11ebn) & MASK64;
    mixed ^= mixed >> 31n;
    high[index] = Number(mixed >> 32n);
    low[index] = Number(mixed & 0xffff_ffffn);
  }
  return [high, low];
})();

function nextCut(data, start) {
  const length = data.length - start;
  if (length <= CHUNK_MIN_BYTES) return length;
  const limit = Math.min(length, CHUNK_MAX_BYTES);
  const normal = Math.min(limit, CHUNK_AVG_BYTES);
  let high = 0;
  let low = 0;
  for (let index = CHUNK_MIN_BYTES; index < limit; index += 1) {
    const byte = data[start + index];
    high = ((high << 1) | (low >>> 31)) >>> 0;
    const sum = ((low << 1) >>> 0) + GEAR_LOW[byte];
    low = sum >>> 0;
    high = (high + GEAR_HIGH[byte] + (sum > 0xffff_ffff ? 1 : 0)) >>> 0;
    const mask = index < normal ? STRICT_HIGH_MASK : RELAXED_HIGH_MASK;
    if ((high & mask) === 0) return index + 1;
  }
  return limit;
}

export function chunkBoundaries(data) {
  const ranges = [];
  for (let start = 0; start < data.length;) {
    const end = start + nextCut(data, start);
    ranges.push([start, end]);
    start = end;
  }
  return ranges;
}

export function wholeBlobId(bytes) {
  return deriveKey(BLOB_CONTEXT, WHOLE_BLOB_TAG, bytes).toString('hex');
}

export function chunkId(bytes) {
  return deriveKey(CHUNK_CONTEXT, bytes).toString('hex');
}

export function chunkManifestBytes(totalBytes, chunks) {
  const out = Buffer.alloc(17 + chunks.length * 36);
  out.writeUInt8(CHUNKER_VERSION, 0);
  out.writeBigUInt64LE(BigInt(totalBytes), 1);
  out.writeBigUInt64LE(BigInt(chunks.length), 9);
  chunks.forEach((chunk, index) => {
    const at = 17 + index * 36;
    Buffer.from(chunk.id, 'hex').copy(out, at);
    out.writeUInt32LE(chunk.bytes, at + 32);
  });
  return out;
}

export function blobId(data) {
  const bytes = typeof data === 'string' ? Buffer.from(data, 'utf8') : data;
  if (bytes.length < CHUNK_THRESHOLD_BYTES) return wholeBlobId(bytes);
  const chunks = chunkBoundaries(bytes).map(([start, end]) => ({
    id: chunkId(bytes.subarray(start, end)),
    bytes: end - start,
  }));
  return deriveKey(BLOB_CONTEXT, CHUNKED_BLOB_TAG, chunkManifestBytes(bytes.length, chunks)).toString('hex');
}

export function manifestId(bytes) {
  return deriveKey(MANIFEST_CONTEXT, bytes).toString('hex');
}

export function decodeManifest(bytes) {
  const entries = [];
  let offset = 0;
  const take = (length) => {
    if (offset + length > bytes.length) throw new Error('zone manifest is truncated');
    const slice = bytes.subarray(offset, offset + length);
    offset += length;
    return slice;
  };
  const u64 = () => Number(take(8).readBigUInt64LE(0));
  const count = u64();
  for (let index = 0; index < count; index += 1) {
    const path = take(u64()).toString('utf8');
    const mode = take(4).readUInt32LE(0);
    const objectId = take(32).toString('hex');
    entries.push({ path, mode, objectId, sizeBytes: u64() });
  }
  if (offset !== bytes.length) throw new Error('zone manifest has trailing bytes');
  return entries;
}

export function upsertOp(path, bytes, mode = FILE_MODE.regular, objectId = blobId(bytes)) {
  return { op: 'upsert', path, mode, object_id: objectId, size_bytes: bytes.length };
}

export function deleteOp(path) {
  return { op: 'delete', path };
}

export function uploadedObject(bytes, objectId = blobId(bytes)) {
  return { object_id: objectId, bytes: Buffer.from(bytes).toString('base64') };
}

export function stageChanges(changes) {
  return changes.map((change) => {
    if (change.delete) return { op: deleteOp(change.path), upload: null };
    const bytes = typeof change.bytes === 'string' ? Buffer.from(change.bytes, 'utf8') : change.bytes;
    const objectId = blobId(bytes);
    return {
      op: upsertOp(change.path, bytes, change.mode ?? FILE_MODE.regular, objectId),
      upload: { objectId, bytes },
    };
  });
}

export function decodeWireObject(object, verify = true) {
  const bytes = Buffer.from(object.bytes, 'base64');
  if (verify && blobId(bytes) !== object.id) {
    throw new Error(`object ${object.id} in zone ${object.zone} does not match its content`);
  }
  return { zone: object.zone, id: object.id, bytes };
}
