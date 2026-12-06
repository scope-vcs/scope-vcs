import assert from 'node:assert/strict';
import test from 'node:test';

import { blake3, deriveKey } from './blake3.mjs';
import {
  blobId, chunkBoundaries, decodeManifest, decodeWireObject, manifestId, stageChanges, wholeBlobId,
} from './native-vcs-objects.mjs';

const CONTEXTS = {
  blob: 'scope/vcs/blob/v1',
  chunk: 'scope/vcs/chunk/v1',
  manifest: 'scope/vcs/manifest/v1',
  delta: 'scope/vcs/delta/v1',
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
  ['chunk', 0, 'fa7f82d6300f11165487c3e50e453a68c6495b521a99a0c7e213af77864c19fc'],
  ['chunk', 1025, '8ff16098a1ef616b3a0d3609d9547b2ac5c635bfc6eee3aef13e6e3dff9123b7'],
  ['chunk', 100000, '1d3a5a938631dec4506b36e0d735237f7db99c784f4a70b48d585c23e9120c90'],
  ['manifest', 0, 'd4647082cbbde3e37b709935cfe3d89e24a567487be0c083b472eabf85d8ddca'],
  ['manifest', 1025, '86e263ea872e8bce35a94a7d09c336733e12c7bf9bcb1b1b179b43ce3d3119ac'],
  ['manifest', 100000, '46e46156b30b6bf02d9e3c84213e551824c68ebf39c016a8036b6713358e36d2'],
  ['delta', 0, 'c5a40217d1f777daee2131a7b6e1db6952617610d84a1e5ba7b9bcb8ced634ec'],
  ['delta', 1025, 'e8b41fd17ed5a7c0266779484dea42e6f2d5c13e2b3902ac6265782afce5bd31'],
  ['delta', 100000, '8bbe70d0ee6d4f69545c298df377b4d67a465117a28b1071b731775ae427ea5c'],
];

const WHOLE_BLOB_VECTORS = [
  [0, 'e34a13229c57f8417ced23c44d1764354a828b542d5e2fd6ae27a3870f20a8ea'],
  [100, '76658662765eb354de36160b0802a178118bd22aada06bba25d0322be28d3bc2'],
  [4096, 'fdea39f457ec6d47ff79200049709937bf48ba8ebd7677625c83227f225a7620'],
  [65536, 'dac3621bca0fcce9f4a6462ff779eee9535e006fc3b8023ab8022baff263a627'],
];

const CHUNKED_BLOB_VECTORS = [
  [9, 262143, '1768db91e2c3d11b9f0698f77137fadf1e5a714b7109ec4f3bb91c12c6ec675d', [262143]],
  [9, 262144, 'de073415fb1fc8c16a669e201f02d026268f7a706218adc4449ef068c5590b94', [262144]],
  [9, 300000, '242ad8af66843c036fbc01e2d7a31d2bce73ee8f3af2acf965a8134a43fdb2d0', [264079, 300000]],
  [9, 1500000, 'cd91df78c8d5ddaba30a911661b2f517fde61224d5288709a597b272d8b71c6a', [264079, 579795, 883746, 992029, 1342043, 1500000]],
  [9, 3145745, '3eec5fcf84fa60651c1e0cfe4b1afb8261c677f97c7f56988e3abbb01ef0adfe', [264079, 579795, 883746, 992029, 1342043, 1643278, 1958648, 2253312, 2567979, 2858869, 2992258, 3145745]],
  [0, 2097152, '49a38d0becaa0dda57e50f292731856402bb81ea4464f45ecc3135257c784012', [1048576, 2097152]],
];

const MANIFEST_HEX = '01000000000000000a000000000000002f646f63732f612e6d64ed810000c73073a5e46afb614ca4c886ac9a055764dca96b1b550d898d1d4754e28fca500100000000000000';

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

test('whole blob ids match scope_vcs::chunking::whole_blob_id', () => {
  for (const [length, expected] of WHOLE_BLOB_VECTORS) {
    assert.equal(wholeBlobId(xorshift(7, length)), expected, String(length));
    assert.equal(blobId(xorshift(7, length)), expected, String(length));
  }
});

test('chunked blob ids and content-defined boundaries match scope_vcs::chunking::blob_id', () => {
  for (const [seed, length, expected, ends] of CHUNKED_BLOB_VECTORS) {
    const data = xorshift(seed, length);
    assert.deepEqual(chunkBoundaries(data).map(([, end]) => end), ends, `${seed}/${length} boundaries`);
    assert.equal(blobId(data), expected, `${seed}/${length} id`);
  }
});

test('zone manifests decode from the canonical Rust encoding and hash to the same manifest id', () => {
  const bytes = Buffer.from(MANIFEST_HEX, 'hex');
  assert.deepEqual(decodeManifest(bytes), [{
    path: '/docs/a.md', mode: 0o100755, sizeBytes: 1,
    objectId: 'c73073a5e46afb614ca4c886ac9a055764dca96b1b550d898d1d4754e28fca50',
  }]);
  assert.equal(manifestId(bytes), 'f10250408ac8046b5f708ecba9c82c1dd16c7ef4c1f1dfa9bdb0159566f9ffdb');
  assert.throws(() => decodeManifest(bytes.subarray(0, bytes.length - 1)), /truncated/);
});

test('staged changes serialize with the Rust DeltaOp wire shape', () => {
  const [upsert, removal] = stageChanges([{ path: '/docs/a.md', bytes: 'a' }, { path: '/docs/b.md', delete: true }]);
  assert.deepEqual(upsert.op, {
    op: 'upsert', path: '/docs/a.md', mode: 33188, size_bytes: 1,
    object_id: 'c73073a5e46afb614ca4c886ac9a055764dca96b1b550d898d1d4754e28fca50',
  });
  assert.deepEqual(removal, { op: { op: 'delete', path: '/docs/b.md' }, upload: null });
});

test('wire objects are verified against their content id', () => {
  const id = 'c73073a5e46afb614ca4c886ac9a055764dca96b1b550d898d1d4754e28fca50';
  assert.equal(decodeWireObject({ zone: 'public', id, bytes: 'YQ==' }).bytes.toString(), 'a');
  assert.throws(() => decodeWireObject({ zone: 'public', id, bytes: 'Yg==' }), /does not match/);
});
