import { zstdCompressSync, zstdDecompressSync } from 'node:zlib';

import { deriveKey } from './blake3.mjs';

export const BLOB_CONTEXT = 'scope/vcs/blob/v1';
export const MANIFEST_CONTEXT = 'scope/vcs/manifest/v1';
export const INLINE_UPLOAD_LIMIT_BYTES = 262_144;
export const FILE_MODE = Object.freeze({ regular: 0o100644, executable: 0o100755, symlink: 0o120000 });
export const NATIVE_PROTOCOL_VERSION = 1;
export const OBJECT_FRAMES_MAGIC = Buffer.from('SVOF');
export const OBJECT_FRAMES_VERSION = 1;
export const OBJECT_FRAMES_VERSION_V2 = 2;
export const OBJECT_FRAMES_VERSION_HEADER = 'x-scope-object-frames';
export const UPLOAD_MAGIC = Buffer.from('SVUP');
export const UPLOAD_VERSION = 1;
export const UPLOAD_CONTENT_TYPE = 'application/octet-stream';
export const MAX_WANTED_OBJECTS = 4096;

const FRAMES_HEADER_BYTES = 10;
const FRAME_HEADER_BYTES = 40;
const PACKED_HEADER_BYTES = 9;
const UPLOAD_HEADER_BYTES = 10;
const FLAG = Object.freeze({ raw: 0, zstd: 1 });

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

function framePayload(bytes, version) {
  if (version === OBJECT_FRAMES_VERSION) return [bytes];
  const compressed = zstdCompressSync(bytes);
  const [flag, stored] = compressed.length < bytes.length ? [FLAG.zstd, compressed] : [FLAG.raw, bytes];
  const header = Buffer.alloc(PACKED_HEADER_BYTES);
  header[0] = flag;
  header.writeBigUInt64LE(BigInt(bytes.length), 1);
  return [header, stored];
}

export function encodeObjectFrames(objects, version = OBJECT_FRAMES_VERSION) {
  if (version !== OBJECT_FRAMES_VERSION && version !== OBJECT_FRAMES_VERSION_V2) throw new Error(`unsupported object frames version ${version}`);
  const header = Buffer.alloc(FRAMES_HEADER_BYTES);
  OBJECT_FRAMES_MAGIC.copy(header, 0);
  header.writeUInt16LE(version, 4);
  header.writeUInt32LE(objects.length, 6);
  const parts = [header];
  for (const { id, bytes } of objects) {
    const payload = framePayload(bytes, version);
    const frame = Buffer.alloc(FRAME_HEADER_BYTES);
    Buffer.from(id, 'hex').copy(frame, 0);
    frame.writeBigUInt64LE(BigInt(payload.reduce((total, part) => total + part.length, 0)), 32);
    parts.push(frame, ...payload);
  }
  return Buffer.concat(parts);
}

function unpackFrame(payload, version) {
  if (version === OBJECT_FRAMES_VERSION) return payload;
  if (payload.length < PACKED_HEADER_BYTES) throw new Error('object frames are truncated');
  const rawLength = Number(payload.readBigUInt64LE(1));
  const stored = payload.subarray(PACKED_HEADER_BYTES);
  if (payload[0] === FLAG.raw) {
    if (stored.length !== rawLength) throw new Error('object frames are malformed: raw length mismatch');
    return stored;
  }
  if (payload[0] !== FLAG.zstd) throw new Error(`object frames are malformed: compression flag ${payload[0]}`);
  const raw = zstdDecompressSync(stored, { maxOutputLength: Math.max(1, rawLength) });
  if (raw.length !== rawLength) throw new Error('object frames are malformed: decompressed length mismatch');
  return raw;
}

export function decodeObjectFrames(buffer) {
  const bytes = Buffer.isBuffer(buffer) ? buffer : Buffer.from(buffer instanceof ArrayBuffer ? new Uint8Array(buffer) : buffer);
  if (bytes.length < FRAMES_HEADER_BYTES || !bytes.subarray(0, 4).equals(OBJECT_FRAMES_MAGIC)) {
    throw new Error('object frames are malformed: bad magic');
  }
  const version = bytes.readUInt16LE(4);
  if (version !== OBJECT_FRAMES_VERSION && version !== OBJECT_FRAMES_VERSION_V2) throw new Error(`unsupported object frames version ${version}`);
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
    const raw = unpackFrame(payload, version);
    if (blobId(raw) !== id) throw new Error(`object frame ${id} does not match its content`);
    objects.push({ id, bytes: raw });
  }
  if (offset !== bytes.length) throw new Error('object frames have trailing bytes');
  return objects;
}

export function encodeUpload(metadata, uploads = []) {
  const json = Buffer.from(JSON.stringify(metadata));
  const header = Buffer.alloc(UPLOAD_HEADER_BYTES);
  UPLOAD_MAGIC.copy(header, 0);
  header.writeUInt16LE(UPLOAD_VERSION, 4);
  header.writeUInt32LE(json.length, 6);
  const frames = encodeObjectFrames(uploads.map(({ objectId, bytes }) => ({ id: objectId, bytes })), OBJECT_FRAMES_VERSION_V2);
  return Buffer.concat([header, json, frames]);
}

export function decodeUpload(buffer) {
  if (buffer.length < UPLOAD_HEADER_BYTES || !buffer.subarray(0, 4).equals(UPLOAD_MAGIC)) throw new Error('upload is malformed: bad magic');
  const version = buffer.readUInt16LE(4);
  if (version !== UPLOAD_VERSION) throw new Error(`unsupported upload version ${version}`);
  const end = UPLOAD_HEADER_BYTES + buffer.readUInt32LE(6);
  if (end > buffer.length) throw new Error('upload is truncated');
  const metadata = JSON.parse(buffer.subarray(UPLOAD_HEADER_BYTES, end).toString('utf8'));
  return { metadata, objects: decodeObjectFrames(buffer.subarray(end)) };
}
