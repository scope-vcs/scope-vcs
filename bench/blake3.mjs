const IV = Uint32Array.of(
  0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
);
const PERMUTATION = [2, 6, 3, 10, 7, 0, 4, 13, 1, 11, 12, 5, 9, 14, 15, 8];
const BLOCK_LEN = 64;
const CHUNK_LEN = 1024;
const CHUNK_START = 1;
const CHUNK_END = 2;
const PARENT = 4;
const ROOT = 8;
const DERIVE_KEY_CONTEXT = 32;
const DERIVE_KEY_MATERIAL = 64;

const SCHEDULE = (() => {
  const rounds = [];
  let order = Array.from({ length: 16 }, (_, index) => index);
  for (let round = 0; round < 7; round += 1) {
    rounds.push(order);
    order = PERMUTATION.map((index) => order[index]);
  }
  return rounds;
})();

function g(state, a, b, c, d, x, y) {
  state[a] = (state[a] + state[b] + x) | 0;
  let value = state[d] ^ state[a];
  state[d] = (value >>> 16) | (value << 16);
  state[c] = (state[c] + state[d]) | 0;
  value = state[b] ^ state[c];
  state[b] = (value >>> 12) | (value << 20);
  state[a] = (state[a] + state[b] + y) | 0;
  value = state[d] ^ state[a];
  state[d] = (value >>> 8) | (value << 24);
  state[c] = (state[c] + state[d]) | 0;
  value = state[b] ^ state[c];
  state[b] = (value >>> 7) | (value << 25);
}

function compress(cv, block, counter, blockLen, flags) {
  const state = new Uint32Array(16);
  state.set(cv, 0);
  state.set(IV.subarray(0, 4), 8);
  state[12] = counter % 0x100000000;
  state[13] = Math.floor(counter / 0x100000000);
  state[14] = blockLen;
  state[15] = flags;
  for (const m of SCHEDULE) {
    g(state, 0, 4, 8, 12, block[m[0]], block[m[1]]);
    g(state, 1, 5, 9, 13, block[m[2]], block[m[3]]);
    g(state, 2, 6, 10, 14, block[m[4]], block[m[5]]);
    g(state, 3, 7, 11, 15, block[m[6]], block[m[7]]);
    g(state, 0, 5, 10, 15, block[m[8]], block[m[9]]);
    g(state, 1, 6, 11, 12, block[m[10]], block[m[11]]);
    g(state, 2, 7, 8, 13, block[m[12]], block[m[13]]);
    g(state, 3, 4, 9, 14, block[m[14]], block[m[15]]);
  }
  for (let index = 0; index < 8; index += 1) {
    state[index] ^= state[index + 8];
    state[index + 8] ^= cv[index];
  }
  return state;
}

function blockWords(bytes, offset, length) {
  const words = new Uint32Array(16);
  if (length === BLOCK_LEN) {
    for (let index = 0; index < 16; index += 1) {
      const at = offset + index * 4;
      words[index] = bytes[at] | (bytes[at + 1] << 8) | (bytes[at + 2] << 16) | (bytes[at + 3] << 24);
    }
    return words;
  }
  for (let index = 0; index < length; index += 1) {
    words[index >> 2] |= bytes[offset + index] << ((index & 3) * 8);
  }
  return words;
}

function chunkOutput(bytes, start, end, key, counter, flags) {
  let cv = key;
  let offset = start;
  let blockFlags = flags | CHUNK_START;
  while (end - offset > BLOCK_LEN) {
    cv = compress(cv, blockWords(bytes, offset, BLOCK_LEN), counter, BLOCK_LEN, blockFlags).subarray(0, 8);
    blockFlags = flags;
    offset += BLOCK_LEN;
  }
  return { cv, block: blockWords(bytes, offset, end - offset), counter, blockLen: end - offset, flags: blockFlags | CHUNK_END };
}

function chainingValue(output) {
  return compress(output.cv, output.block, output.counter, output.blockLen, output.flags).subarray(0, 8);
}

function parentOutput(left, right, key, flags) {
  const block = new Uint32Array(16);
  block.set(left, 0);
  block.set(right, 8);
  return { cv: key, block, counter: 0, blockLen: BLOCK_LEN, flags: flags | PARENT };
}

function hashWords(bytes, key, flags) {
  const chunks = Math.max(1, Math.ceil(bytes.length / CHUNK_LEN));
  const stack = [];
  for (let chunk = 0; chunk < chunks - 1; chunk += 1) {
    let cv = chainingValue(chunkOutput(bytes, chunk * CHUNK_LEN, (chunk + 1) * CHUNK_LEN, key, chunk, flags));
    for (let total = chunk + 1; (total & 1) === 0; total = Math.floor(total / 2)) {
      cv = chainingValue(parentOutput(stack.pop(), cv, key, flags));
    }
    stack.push(cv);
  }
  let output = chunkOutput(bytes, (chunks - 1) * CHUNK_LEN, bytes.length, key, chunks - 1, flags);
  while (stack.length) output = parentOutput(stack.pop(), chainingValue(output), key, flags);
  return compress(output.cv, output.block, 0, output.blockLen, output.flags | ROOT).subarray(0, 8);
}

function wordsToBytes(words) {
  const out = Buffer.alloc(32);
  words.forEach((word, index) => out.writeUInt32LE(word >>> 0, index * 4));
  return out;
}

function asBytes(value) {
  if (typeof value === 'string') return Buffer.from(value, 'utf8');
  if (value instanceof Uint8Array) return value;
  throw new TypeError('BLAKE3 input must be a string or Uint8Array');
}

export function blake3(input) {
  return wordsToBytes(hashWords(asBytes(input), IV, 0));
}

export function deriveKey(context, ...parts) {
  const contextKey = hashWords(Buffer.from(context, 'utf8'), IV, DERIVE_KEY_CONTEXT);
  const material = parts.length === 1 ? asBytes(parts[0]) : Buffer.concat(parts.map(asBytes));
  return wordsToBytes(hashWords(material, contextKey, DERIVE_KEY_MATERIAL));
}
