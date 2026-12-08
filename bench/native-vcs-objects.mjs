import { deriveKey } from './blake3.mjs';

export const BLOB_CONTEXT = 'scope/vcs/blob/v1';
export const MANIFEST_CONTEXT = 'scope/vcs/manifest/v1';
export const INLINE_UPLOAD_LIMIT_BYTES = 262_144;
export const FILE_MODE = Object.freeze({ regular: 0o100644, executable: 0o100755, symlink: 0o120000 });
export const NATIVE_PROTOCOL_VERSION = 1;
export const OBJECT_FRAMES_MAGIC = Buffer.from('SVOF');
export const OBJECT_FRAMES_VERSION = 1;
export const MAX_WANTED_OBJECTS = 4096;

const FRAMES_HEADER_BYTES = 10;
const FRAME_HEADER_BYTES = 40;

const MANIFEST_FORMAT_VERSION = 1;
const CHUNKED_ROOT_VERSION = 2;

export function blobId(data) {
  const bytes = typeof data === 'string' ? Buffer.from(data, 'utf8') : data;
  return deriveKey(BLOB_CONTEXT, bytes).toString('hex');
}

export function manifestId(bytes) {
  return deriveKey(MANIFEST_CONTEXT, bytes).toString('hex');
}

function u64(value) {
  const out = Buffer.alloc(8);
  out.writeBigUInt64LE(BigInt(value));
  return out;
}

export function encodeManifest(entries) {
  const parts = [Buffer.from([MANIFEST_FORMAT_VERSION]), u64(entries.length)];
  const sorted = [...entries].sort((left, right) => Buffer.compare(Buffer.from(left.path), Buffer.from(right.path)));
  for (const entry of sorted) {
    const path = Buffer.from(entry.path);
    const mode = Buffer.alloc(4);
    mode.writeUInt32LE(entry.mode);
    parts.push(u64(path.length), path, mode, Buffer.from(entry.objectId, 'hex'), u64(entry.sizeBytes));
  }
  return Buffer.concat(parts);
}

export function chunkedManifestRoot(chunkIds) {
  return manifestId(Buffer.concat([
    Buffer.from([CHUNKED_ROOT_VERSION]), u64(chunkIds.length), ...chunkIds.map((id) => Buffer.from(id, 'hex')),
  ]));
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

export function encodeObjectFrames(objects) {
  const header = Buffer.alloc(FRAMES_HEADER_BYTES);
  OBJECT_FRAMES_MAGIC.copy(header, 0);
  header.writeUInt16LE(OBJECT_FRAMES_VERSION, 4);
  header.writeUInt32LE(objects.length, 6);
  const parts = [header];
  for (const { id, bytes } of objects) {
    const frame = Buffer.alloc(FRAME_HEADER_BYTES);
    Buffer.from(id, 'hex').copy(frame, 0);
    frame.writeBigUInt64LE(BigInt(bytes.length), 32);
    parts.push(frame, bytes);
  }
  return Buffer.concat(parts);
}

export function decodeObjectFrames(buffer) {
  const bytes = Buffer.isBuffer(buffer) ? buffer : Buffer.from(buffer instanceof ArrayBuffer ? new Uint8Array(buffer) : buffer);
  if (bytes.length < FRAMES_HEADER_BYTES || !bytes.subarray(0, 4).equals(OBJECT_FRAMES_MAGIC)) {
    throw new Error('object frames are malformed: bad magic');
  }
  const version = bytes.readUInt16LE(4);
  if (version !== OBJECT_FRAMES_VERSION) throw new Error(`unsupported object frames version ${version}`);
  const count = bytes.readUInt32LE(6);
  let offset = FRAMES_HEADER_BYTES;
  if (count > Math.floor((bytes.length - offset) / FRAME_HEADER_BYTES)) throw new Error('object frames are malformed: count exceeds body');
  const objects = [];
  for (let index = 0; index < count; index += 1) {
    if (offset + FRAME_HEADER_BYTES > bytes.length) throw new Error('object frames are truncated');
    const id = bytes.subarray(offset, offset + 32).toString('hex');
    const length = bytes.readBigUInt64LE(offset + 32);
    offset += FRAME_HEADER_BYTES;
    if (length > BigInt(bytes.length - offset)) throw new Error('object frames are truncated');
    const payload = bytes.subarray(offset, offset + Number(length));
    offset += payload.length;
    if (blobId(payload) !== id) throw new Error(`object frame ${id} does not match its content`);
    objects.push({ id, bytes: payload });
  }
  if (offset !== bytes.length) throw new Error('object frames have trailing bytes');
  return objects;
}
