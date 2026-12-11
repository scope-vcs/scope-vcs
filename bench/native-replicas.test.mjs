import assert from 'node:assert/strict';
import test from 'node:test';
import { auditReplicas } from './native-replicas.mjs';

test('every expected replica must report compatible native storage settings for this deployment', async () => {
  const line = (replica, overrides) => JSON.stringify({
    message: 'native VCS storage policy', deployment: 'current', replica, archive: false, evict: false,
    rotate_inline: false, replace_slabs: false, delete_retired: false, keep_seqs: 1, keep_seconds: 0, writer: 1, readers: '1,2', cohort: 'a'.repeat(64), prune: false, ...overrides,
  });
  const audit = second => auditReplicas('current', ['a', 'b'], [line('a'), line('b', second)]);
  assert.equal((await audit({})).policy.writer, 1);
  await assert.rejects(audit({ deployment: 'previous' }), /Missing/);
  await assert.rejects(audit({ readers: '1' }), /differs/);
  await assert.rejects(audit({ prune: true }), /destructive/);
  await assert.rejects(audit({ writer: 3 }), /Invalid/);
});
