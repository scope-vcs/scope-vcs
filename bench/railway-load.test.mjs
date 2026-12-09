import assert from 'node:assert/strict';
import test from 'node:test';

import { assertSafeTarget, validateTargetKind } from './target-safety.mjs';

test('load target guard accepts only local or loadtest hosts', () => {
  assert.doesNotThrow(() => assertSafeTarget('http://localhost:8080'));
  assert.doesNotThrow(() => assertSafeTarget('https://scope-api-loadtest.up.railway.app'));
  assert.throws(() => assertSafeTarget('https://scope-api-production.up.railway.app'), /refusing non-loadtest target/);
  assert.throws(() => assertSafeTarget('https://notloadtest.example.com'), /refusing non-loadtest target/);
});

test('load target guard requires an explicit staging opt-in', () => {
  assert.throws(() => assertSafeTarget('https://scope-api-staging.up.railway.app'), /refusing non-loadtest target/);
  assert.doesNotThrow(() => assertSafeTarget('https://scope-api-staging.up.railway.app', 'staging'));
  assert.throws(
    () => assertSafeTarget('https://scope-api-production.up.railway.app', 'staging'),
    /refusing non-staging target/,
  );
  assert.throws(() => validateTargetKind('production'), /must be loadtest, staging, or preview/);
});

test('load target guard accepts preview hosts only with an explicit opt-in', () => {
  const preview = 'https://scope-api-pr-880.up.railway.app';
  assert.throws(() => assertSafeTarget(preview), /refusing non-loadtest target/);
  assert.doesNotThrow(() => assertSafeTarget(preview, 'preview'));
  assert.doesNotThrow(() => assertSafeTarget('https://scope-git-pr-12.up.railway.app', 'preview'));
  assert.doesNotThrow(() => assertSafeTarget('http://localhost:8080', 'preview'));
  for (const host of [
    'https://scope-api-production.up.railway.app',
    'https://scope-api-pr-abc.up.railway.app',
    'https://scope-api-loadtest.up.railway.app',
    'https://scope-api-xpr-880.up.railway.app',
    'https://scope-api-production-pr-880.up.railway.app',
    'https://api.example.com/pr-880',
  ]) {
    assert.throws(() => assertSafeTarget(host, 'preview'), /refusing non-preview target/, host);
  }
});
