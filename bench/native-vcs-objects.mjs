import { deriveKey } from './blake3.mjs';

export const BLOB_CONTEXT = 'scope/vcs/blob/v1';
export const MANIFEST_CONTEXT = 'scope/vcs/manifest/v1';
export const INLINE_UPLOAD_LIMIT_BYTES = 262_144;
export const FILE_MODE = Object.freeze({ regular: 0o100644, executable: 0o100755, symlink: 0o120000 });

const MANIFEST_FORMAT_VERSION = 1;

export function blobId(data) {
  const bytes = typeof data === 'string' ? Buffer.from(data, 'utf8') : data;
  return deriveKey(BLOB_CONTEXT, bytes).toString('hex');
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
  const version = take(1)[0];
  if (version !== MANIFEST_FORMAT_VERSION) throw new Error(`unsupported zone manifest version ${version}`);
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
