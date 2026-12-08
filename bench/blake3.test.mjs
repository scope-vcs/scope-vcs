import assert from 'node:assert/strict';
import test from 'node:test';

import { blake3, deriveKey } from './blake3.mjs';
import {
  OBJECT_FRAMES_VERSION_V2, blobId, decodeManifest, decodeObjectFrames, decodeUpload, decodeWireObject, encodeObjectFrames,
  encodeUpload, manifestId, stageChanges,
} from './native-vcs-objects.mjs';

const CONTEXTS = {
  blob: 'scope/vcs/blob/v1',
  manifest: 'scope/vcs/manifest/v1',
};

const DERIVE_VECTORS = [
  ['blob', 0, 'aae80ecc556de21ba61e7b9561611d641b03bd6fe9fb790fe35df7c2c801d344'],
  ['blob', 1, 'e9f99d8e4e1daa7ff435a77f0d06fb1483c72ed4f5d6be810ae6c37c0cd190ad'],
  ['blob', 63, '78a11444b9dd922eae42bcb7bfe017b38423a167639335480f7523c9757e0eef'],
  ['blob', 64, '17c37ad7ddead28057f1a293544828eb0b692609be54cbc803c3b9e4ac66e691'],
  ['blob', 65, 'b1866128d0506c201f393a7ac54abd6fdceadb437bb474971336d884263d7bef'],
  ['blob', 1023, '91e17db263a91fdb925cc79ea129de67b19256d61ae6e525eb2781809bf8f5d7'],
  ['blob', 1024, 'e040213ab02904ae893ed814acc7965eaad47b08706cdcde7c0235772e32423b'],
  ['blob', 1025, '772473d0ea0727341976229209ca43d0cfa380652424eef1c4189d302b745222'],
  ['blob', 2048, '48d28c0e0438bd4e08ca50a6c214c6bc27bb9e15e8d44b39625db24db7c7ef19'],
  ['blob', 3073, '45abcc36abd8108305ecb039e94ddae5fc556e3498756cf503dda28326c27085'],
  ['blob', 16389, '1c30cb544995a1bdeccf9f0a31102ab38956ae542b914c9ee86fb6e3998ce4e7'],
  ['blob', 100000, '30492b392ea7d4147e26cea005fbf3459f671e31a2ea86354d388550095918a1'],
  ['manifest', 0, 'd4647082cbbde3e37b709935cfe3d89e24a567487be0c083b472eabf85d8ddca'],
  ['manifest', 1025, '86e263ea872e8bce35a94a7d09c336733e12c7bf9bcb1b1b179b43ce3d3119ac'],
  ['manifest', 100000, '46e46156b30b6bf02d9e3c84213e551824c68ebf39c016a8036b6713358e36d2'],
];

const BLOB_VECTORS = [
  [0, 'aae80ecc556de21ba61e7b9561611d641b03bd6fe9fb790fe35df7c2c801d344'],
  [100, 'ee6798a50de4068c30a6181675ca6cca78c885a88117c76bdc781f0b59d7ef5f'],
  [4096, '9111a55beddc200a2f072465cab6ae53ccd2ec4fe74c95fbe4191a39b2fc9330'],
  [65536, '41ebf4c6c3b8b6b8122691945303ad5d22754f2385408cbedc159f8025aa21c0'],
  [300000, '8eadfa2503cfde3caeb0104d5b2b5e932a16523d76eef9304084ddcd314aeb91'],
];

const A_BLOB_ID = '6ec3efa1b1eff23b39c7bbfee90c21fad39ad27560b0681af3514098a9517d9f';

const MANIFEST_HEX = '0101000000000000000a000000000000002f646f63732f612e6d64ed8100006ec3efa1b1eff23b39c7bbfee90c21fad39ad27560b0681af3514098a9517d9f0100000000000000';

function xorshift(seed, length) {
  const out = Buffer.alloc(length);
  if (seed === 0) return out;
  let state = seed >>> 0;
  for (let index = 0; index < length; index += 1) {
    state ^= state << 13; state >>>= 0;
    state ^= state >>> 17;
    state ^= state << 5; state >>>= 0;
    out[index] = state & 0xff;
  }
  return out;
}

test('plain BLAKE3 matches the published empty-input digest', () => {
  assert.equal(blake3('').toString('hex'), 'af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262');
});

test('derive_key matches Rust blake3 across block and chunk boundaries for every Scope context', () => {
  for (const [context, length, expected] of DERIVE_VECTORS) {
    assert.equal(deriveKey(CONTEXTS[context], xorshift(1, length)).toString('hex'), expected, `${context} ${length}`);
  }
});

test('derive_key hashes multiple parts as one concatenated input', () => {
  const input = xorshift(1, 2048);
  assert.equal(deriveKey(CONTEXTS.blob, input.subarray(0, 700), input.subarray(700)).toString('hex'), DERIVE_VECTORS[8][2]);
});

test('blob ids match scope_vcs::blob_id for small and slab-sized content', () => {
  for (const [length, expected] of BLOB_VECTORS) {
    assert.equal(blobId(xorshift(7, length)), expected, String(length));
  }
  assert.equal(blobId('a'), A_BLOB_ID);
});

test('zone manifests decode from the canonical Rust encoding and hash to the same manifest id', () => {
  const bytes = Buffer.from(MANIFEST_HEX, 'hex');
  assert.deepEqual(decodeManifest(bytes), [{
    path: '/docs/a.md', mode: 0o100755, sizeBytes: 1,
    objectId: A_BLOB_ID,
  }]);
  assert.equal(manifestId(bytes), '706c71cafe87b3fd8c565d5413574aa6ee2a7ba672648884f5f297ef5db726a2');
  assert.throws(() => decodeManifest(bytes.subarray(0, bytes.length - 1)), /truncated/);
  assert.throws(() => decodeManifest(Buffer.concat([Buffer.from([2]), bytes.subarray(1)])), /version/);
});

test('staged changes serialize with the Rust DeltaOp wire shape', () => {
  const [upsert, removal] = stageChanges([{ path: '/docs/a.md', bytes: 'a' }, { path: '/docs/b.md', delete: true }]);
  assert.deepEqual(upsert.op, {
    op: 'upsert', path: '/docs/a.md', mode: 33188, size_bytes: 1,
    object_id: A_BLOB_ID,
  });
  assert.deepEqual(removal, { op: { op: 'delete', path: '/docs/b.md' }, upload: null });
});

test('wire objects are verified against their content id', () => {
  const id = A_BLOB_ID;
  assert.equal(decodeWireObject({ zone: 'public', id, bytes: 'YQ==' }).bytes.toString(), 'a');
  assert.throws(() => decodeWireObject({ zone: 'public', id, bytes: 'Yg==' }), /does not match/);
});

test('object frames round-trip and match the Rust frames layout', () => {
  const objects = [{ id: blobId('a'), bytes: Buffer.from('a') }, { id: blobId(''), bytes: Buffer.alloc(0) }];
  const encoded = encodeObjectFrames(objects);
  assert.equal(encoded.subarray(0, 10).toString('hex'), '53564f46010002000000');
  assert.equal(encoded.length, 10 + 40 + 1 + 40);
  assert.deepEqual(decodeObjectFrames(encoded).map(({ id, bytes }) => [id, bytes.toString()]), [[A_BLOB_ID, 'a'], [blobId(''), '']]);
  assert.deepEqual(decodeObjectFrames(encoded.buffer.slice(encoded.byteOffset, encoded.byteOffset + encoded.length)).length, 2);
  assert.deepEqual(decodeObjectFrames(encodeObjectFrames([])), []);
});

test('object frames reject tampered payloads, ids, magic, and versions', () => {
  const encoded = encodeObjectFrames([{ id: A_BLOB_ID, bytes: Buffer.from('a') }]);
  const tamper = (offset, value) => {
    const copy = Buffer.from(encoded);
    copy[offset] = value;
    return copy;
  };
  assert.throws(() => decodeObjectFrames(tamper(50, 0x62)), /does not match its content/);
  assert.throws(() => decodeObjectFrames(tamper(10, encoded[10] ^ 1)), /does not match its content/);
  assert.throws(() => decodeObjectFrames(tamper(0, 0x58)), /bad magic/);
  assert.throws(() => decodeObjectFrames(tamper(4, 3)), /unsupported object frames version 3/);
});

test('v2 object frames compress per frame, keep tiny frames raw, and reject tampering', () => {
  const big = Buffer.from('export const value = 1;\n'.repeat(512));
  const objects = [{ id: A_BLOB_ID, bytes: Buffer.from('a') }, { id: blobId(big), bytes: big }];
  const encoded = encodeObjectFrames(objects, OBJECT_FRAMES_VERSION_V2);
  assert.equal(encoded.readUInt16LE(4), 2);
  assert.equal(encoded[50], 0);
  assert.equal(encoded[10 + 40 + 9 + 1 + 40], 1);
  assert.ok(encoded.length * 10 < encodeObjectFrames(objects).length);
  assert.deepEqual(decodeObjectFrames(encoded).map(({ bytes }) => bytes.length), [1, big.length]);
  const flag = Buffer.from(encoded);
  flag[50] = 7;
  assert.throws(() => decodeObjectFrames(flag), /compression flag 7/);
  const forged = encodeObjectFrames([{ id: A_BLOB_ID, bytes: big }], OBJECT_FRAMES_VERSION_V2);
  assert.throws(() => decodeObjectFrames(forged), /does not match its content/);
});

test('binary uploads carry JSON metadata and v2 frames, far smaller than base64 JSON', () => {
  const bytes = Buffer.from('fn main() {}\n'.repeat(512));
  const metadata = { ticket_id: 't', message: 'm', ops: [] };
  const encoded = encodeUpload(metadata, [{ objectId: blobId(bytes), bytes }]);
  assert.equal(encoded.subarray(0, 6).toString('hex'), '535655500100');
  const json = JSON.stringify({ ...metadata, uploaded_objects: [{ object_id: blobId(bytes), bytes: bytes.toString('base64') }] });
  assert.ok(encoded.length * 10 < json.length, `${encoded.length} vs ${json.length}`);
  const decoded = decodeUpload(encoded);
  assert.deepEqual(decoded.metadata, metadata);
  assert.ok(decoded.objects[0].bytes.equals(bytes));
  const tampered = Buffer.from(encoded);
  tampered[tampered.length - 1] ^= 1;
  assert.throws(() => decodeUpload(tampered));
  assert.throws(() => decodeUpload(Buffer.from('SVUPxx')), /bad magic/);
  const truncated = Buffer.from(encoded);
  truncated.writeUInt32LE(0xffffffff, 6);
  assert.throws(() => decodeUpload(truncated), /truncated/);
});

test('object frames reject truncation, inflated counts and lengths, and trailing bytes', () => {
  const encoded = encodeObjectFrames([{ id: A_BLOB_ID, bytes: Buffer.from('a') }]);
  for (let length = 0; length < encoded.length; length += 1) {
    assert.throws(() => decodeObjectFrames(encoded.subarray(0, length)), /malformed|truncated/, String(length));
  }
  const inflatedCount = Buffer.from(encoded);
  inflatedCount.writeUInt32LE(2, 6);
  assert.throws(() => decodeObjectFrames(inflatedCount), /count exceeds body|truncated/);
  const inflatedLength = Buffer.from(encoded);
  inflatedLength.writeBigUInt64LE(2n ** 63n, 42);
  assert.throws(() => decodeObjectFrames(inflatedLength), /truncated/);
  assert.throws(() => decodeObjectFrames(Buffer.concat([encoded, Buffer.from([0])])), /trailing bytes/);
});
