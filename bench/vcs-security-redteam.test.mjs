import assert from 'node:assert/strict';
import test from 'node:test';

import { NativeVcsClient } from './native-vcs-client.mjs';
import { NativeVcsStub } from './native-vcs-stub.mjs';
import { PRIVATE_RULE, TRAVERSAL_PATH, normalizeRejection, overlapAncestor } from './vcs-redteam-checks.mjs';
import { inviteToken, redTeamClients, redTeamConfig, runRedTeam, withPrivateRule } from './vcs-security-redteam.mjs';

const INVARIANTS = [
  '1-dedup-oracle', '2-proof-of-possession', '3-cross-zone-slab', 'want_list_zone_isolation', '4-rule-rejection',
  '5-view-isolation', 'canonical_path_validation', 'cross_zone_overlap_no_oracle',
];

async function withStub(options, run) {
  const stub = new NativeVcsStub(options);
  const apiUrl = await stub.listen();
  try { return await run(apiUrl, stub); } finally { await stub.close(); }
}

function clients(apiUrl, publicToken) {
  return redTeamClients(
    { apiUrl, token: 'owner-token', publicToken, timeoutMs: 10_000 },
    { owner: 'acme', repo: 'loadtest-vcs-redteam', fullView: 'private' },
  );
}

function failedInvariants(result) {
  return [...new Set(result.checks.filter(({ ok }) => !ok).map(({ invariant }) => invariant))];
}

test('every invariant passes against a server that enforces zone isolation with a public member', async () => {
  await withStub({}, async (apiUrl, stub) => {
    const result = await runRedTeam(clients(apiUrl, 'member-token'));
    assert.deepEqual(result.checks.filter(({ ok }) => !ok), []);
    assert.equal(result.ok, true);
    assert.deepEqual([...new Set(result.checks.map(({ invariant }) => invariant))], INVARIANTS);
    assert.ok(result.checks.length >= 20);
    assert.ok(stub.requests.some(({ action, view, user }) => action === 'merge' && view === 'public' && user === 'member'));
    assert.ok(stub.requests.some(({ action, user }) => action === 'slabs' && user === 'member'));
    assert.ok(stub.requests.some(({ action, view, user }) => action === 'objects' && view === 'public' && user === 'member'));
  });
});

test('without a public token the owner probes the public view through direct applies', async () => {
  await withStub({}, async (apiUrl, stub) => {
    const result = await runRedTeam(clients(apiUrl, null));
    assert.deepEqual(result.checks.filter(({ ok }) => !ok), []);
    assert.equal(stub.requests.some(({ user }) => user === 'member'), false);
    assert.ok(stub.requests.some(({ action, view }) => action === 'apply' && view === 'public'));
  });
});

test('a dedup oracle leak fails only the dedup invariant', async () => {
  await withStub({ leakDedup: true }, async (apiUrl) => {
    const result = await runRedTeam(clients(apiUrl, 'member-token'));
    assert.equal(result.ok, false);
    assert.deepEqual(failedInvariants(result), ['1-dedup-oracle']);
  });
});

test('a want-list that serves private blobs to the public view fails only the want-list invariant', async () => {
  await withStub({ leakObjects: true }, async (apiUrl) => {
    const result = await runRedTeam(clients(apiUrl, 'member-token'));
    assert.equal(result.ok, false);
    assert.deepEqual(failedInvariants(result), ['want_list_zone_isolation']);
    const failures = result.checks.filter(({ ok }) => !ok).map(({ name }) => name);
    assert.ok(failures.some((name) => /returns 0 objects for a private-only small blob/.test(name)));
    assert.ok(failures.some((name) => /byte-identical to a nonexistent id/.test(name)));
  });
});

test('an existence oracle in path rejections fails the rule invariant', async () => {
  await withStub({ existenceOracle: true }, async (apiUrl) => {
    const result = await runRedTeam(clients(apiUrl, 'member-token'));
    assert.deepEqual(failedInvariants(result), ['4-rule-rejection']);
    const failure = result.checks.find(({ ok }) => !ok);
    assert.match(failure.name, /indistinguishable/);
  });
});

test('a server accepting path traversal fails only the canonical path invariant', async () => {
  await withStub({ lenientPaths: true }, async (apiUrl) => {
    const result = await runRedTeam(clients(apiUrl, 'member-token'));
    assert.deepEqual(failedInvariants(result), ['canonical_path_validation']);
    assert.ok(result.checks.filter(({ ok }) => !ok).every(({ name }) => name.includes(TRAVERSAL_PATH)));
  });
});

test('an overlap rejection that reveals private descendants fails only the overlap invariant', async () => {
  await withStub({ overlapOracle: true }, async (apiUrl) => {
    const result = await runRedTeam(clients(apiUrl, 'member-token'));
    assert.deepEqual(failedInvariants(result), ['cross_zone_overlap_no_oracle']);
    assert.match(result.checks.find(({ ok }) => !ok).name, /identical before and after/);
  });
});

test('the overlap probe targets a strict ancestor of the private rule', () => {
  assert.equal(PRIVATE_RULE.path, '/secret/**');
  assert.equal(overlapAncestor(), '/secret');
  assert.equal(overlapAncestor({ path: '/private/secret.txt' }), '/private');
  assert.equal(overlapAncestor({ path: '/private/deep/**' }), '/private');
});

test('an unreachable native API records a seed failure instead of passing', async () => {
  const result = await runRedTeam(clients('http://127.0.0.1:9', 'member-token'));
  assert.equal(result.ok, false);
  assert.deepEqual(result.checks.map(({ invariant }) => invariant), ['seed']);
});

test('the native client speaks the exact Rust route shapes', async () => {
  await withStub({}, async (apiUrl, stub) => {
    const owner = new NativeVcsClient({ apiUrl, token: 'owner-token', owner: 'a b', repo: 'r', view: 'private' });
    assert.equal(owner.path('open'), '/vcs/v1/private/a%20b/r/open');
    const pushed = await owner.push({ changes: [{ path: '/docs/a.md', bytes: 'a' }], message: 'm' });
    assert.equal(pushed.ok, true, pushed.error);
    assert.deepEqual(pushed.json.frontier, { private: 0, public: 1 });
    assert.equal(pushed.uploadedObjects, 1);
    const again = await owner.push({ changes: [{ path: '/docs/b.md', bytes: 'a' }], message: 'm' });
    assert.equal(again.uploadedObjects, 0);
    const cloned = await owner.withView('public').clone();
    assert.equal(cloned.ok, true, cloned.error);
    assert.equal(cloned.objects, 1);
    assert.equal(cloned.objectBatches, 1);
    assert.deepEqual(stub.requests.map(({ action }) => action), ['prepare', 'apply', 'prepare', 'apply', 'open', 'objects']);
  });
});

test('configuration helpers add the private rule and parse invite tokens', () => {
  const config = withPrivateRule({ files: { default: 'public', rules: [{ path: '/secret/**', zone: 'public' }, { path: '/x/**', zone: 'private' }] } });
  assert.deepEqual(config.files.rules, [{ path: '/x/**', zone: 'private' }, { path: '/secret/**', zone: 'private' }]);
  assert.equal(inviteToken('https://app.example/invites/tok_123'), 'tok_123');
  assert.throws(() => inviteToken('https://app.example/'), /no token/);
  assert.equal(normalizeRejection('path /secret/a is outside', '/secret/a'), 'path <path> is outside');
  const parsed = redTeamConfig({ SCOPE_BENCH_API_URL: 'https://scope-api-pr-12.up.railway.app/', SCOPE_BENCH_AUTH_TOKEN: 't' });
  assert.equal(parsed.apiUrl, 'https://scope-api-pr-12.up.railway.app');
  assert.equal(parsed.targetKind, 'preview');
  assert.equal(parsed.publicToken, null);
});
