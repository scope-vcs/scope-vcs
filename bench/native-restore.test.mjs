import assert from 'node:assert/strict';
import test from 'node:test';
import { verifiedRestore } from './native-restore.mjs';

test('restore evidence covers all expected views, recovery data and the backup point', () => {
  const digest = 'a'.repeat(64);
  const sample = {
    inventory: {
      repo_id: 'owner/repo', incarnation_id: 'first', missing: { count: 0 }, unavailable: { count: 0 }, corrupt: { count: 0 },
      pending_without_object: 0, pending_by_key: {}, archives_by_key: { 2: 1 }, slabs_by_key: { 2: 1 },
      retired_by_key: { 1: 1 }, inline_by_key: {}, request_pins: 1, open_request_heads: 1, invalidated_request_heads: 0,
      zones: { public: { head: 3, history_floor: 0, coverage: { archived_through: 2 } } },
    },
    views: { public: { checkout: digest, history: digest, request_diffs: digest, merge_bases: digest, git_export: digest } },
  };
  const backup = { writer_version: 2, captured_at_unix: 10, views: ['public'] };
  const compare = (copy, options = {}) => verifiedRestore(sample, copy, { ...backup, ...options }, 11);
  assert.equal(compare(sample).archived_through.public, 2);
  assert.throws(() => compare(sample, { views: ['private', 'public'] }), /coverage/);
  assert.throws(() => compare(sample, { captured_at_unix: 12 }), /backup time/);
  const copy = structuredClone(sample);
  copy.views.public.merge_bases = 'b'.repeat(64);
  assert.throws(() => compare(copy), /merge_bases/);
  copy.inventory.missing.count++;
  assert.throws(() => compare(copy), /missing/);
});
