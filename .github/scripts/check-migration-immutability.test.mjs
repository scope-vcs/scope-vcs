import assert from 'node:assert/strict';
import test from 'node:test';
import { execFileSync, spawnSync } from 'node:child_process';
import { mkdtempSync, mkdirSync, writeFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { checkMigrationSources, migrationDigest } from './check-migration-immutability.mjs';

const name = 'm0147_add_example.rs';
const baseline = 'm0146_current_schema_baseline.sql';
const original = 'CREATE TABLE example (state text);';
const sources = { [name]: original, [baseline]: original, 'm0146_bridged_ledger.txt': 'm0084_current_schema_baseline\n' };
const locked = Object.fromEntries(Object.entries(sources).map(([path, contents]) => [path, migrationDigest(contents)]));

test('unchanged definitions and appended migrations pass', () => {
  assert.deepEqual(checkMigrationSources(sources, locked, locked), []);
  const next = 'm0158_breaking_example.rs';
  assert.deepEqual(checkMigrationSources({ ...sources, [next]: 'ALTER TABLE example;' },
    { ...locked, [next]: migrationDigest('ALTER TABLE example;') }, locked), []);
});

test('a new migration declares whether the running release survives it, and cannot claim so falsely', () => {
  const append = (next, sql) => checkMigrationSources({ ...sources, [next]: sql }, { ...locked, [next]: migrationDigest(sql) }, locked).join('\n');
  assert.match(append('m0158_example.rs', 'CREATE TABLE other (id text);'), /name new migrations/);
  for (const sql of [
    'CREATE TABLE other (id text NOT NULL REFERENCES example(id) ON DELETE CASCADE, by text REFERENCES users ON DELETE SET NULL);',
    'ALTER TABLE example ADD COLUMN note text, ADD COLUMN flag boolean NOT NULL DEFAULT false;',
    'CREATE INDEX example_state ON example (state);',
  ]) assert.equal(append('m0158_additive_example.rs', sql), '', sql);
  for (const sql of [
    'ALTER TABLE example DROP COLUMN state;', 'ALTER TABLE example RENAME COLUMN state TO status;',
    'ALTER TABLE example ADD COLUMN flag boolean NOT NULL;', 'ALTER TABLE example ALTER COLUMN state SET NOT NULL;',
    'ALTER TABLE example ADD CONSTRAINT known CHECK (state <> $$x$$);', 'CREATE UNIQUE INDEX one ON example (state);',
    'CREATE TABLE other (id text REFERENCES example(id));', 'UPDATE example SET state = NULL;', 'manager.drop_table(table)',
  ]) {
    assert.match(append('m0158_additive_example.rs', sql), /can break the running release/, sql);
    assert.equal(append('m0158_breaking_example.rs', sql), '', sql);
  }
});

test('editing an applied definition or the frozen baseline fails', () => {
  for (const path of Object.keys(sources)) {
    assert.match(checkMigrationSources({ ...sources, [path]: `${sources[path]} changed` }, locked).join('\n'), /definition changed/);
  }
});

test('updating the checksum as well cannot conceal edits from PR checks', () => {
  const edited = { ...sources, [name]: 'changed' };
  const relocked = { ...locked, [name]: migrationDigest('changed') };
  assert.match(checkMigrationSources(edited, relocked, locked).join('\n'), /existing migration lock cannot change/);
});

test('removing migration sources or both source and checksum fails', () => {
  const remaining = { ...sources }; delete remaining[name];
  assert.match(checkMigrationSources(remaining, locked).join('\n'), /source is missing/);
  const reduced = { ...locked }; delete reduced[name];
  assert.match(checkMigrationSources(remaining, reduced, locked).join('\n'), /cannot change or disappear/);
});

test('new definitions must be locked and lock entries must identify migration definitions', () => {
  assert.match(checkMigrationSources({ ...sources, 'm0148_next.rs': 'new' }, locked).join('\n'), /new migration needs/);
  for (const path of ['mod.rs', 'schema_inventory.sql', 'current_schema.sql']) {
    assert.match(checkMigrationSources(sources, { ...locked, [path]: migrationDigest('module') }).join('\n'), /invalid migration lock entry|must not reappear/);
  }
});

test('only explicitly retired lock entries may disappear from the base lock', () => {
  const squashed = ['baseline_ledger.txt', 'current_schema.sql', 'm0043_retire_git_manifests.rs', 'm0083_request_workflow_changes.rs',
    'm0084_bridged_ledger.txt', 'm0084_current_schema_baseline.sql', 'm0084_request_review_bases.rs', 'm0145_drop_legacy_cleanup_tables.rs'];
  const base = { ...locked, ...Object.fromEntries(squashed.map((path) => [path, migrationDigest(path)])) };
  assert.deepEqual(checkMigrationSources(sources, locked, base), []);
  for (const path of squashed) {
    const reappeared = { ...locked, [path]: base[path] };
    assert.match(checkMigrationSources({ ...sources, [path]: path }, reappeared, base).join('\n'), /retired migration lock entry must not reappear/);
    assert.match(checkMigrationSources({ ...sources, [path]: path }, reappeared).join('\n'), /retired migration lock entry must not reappear/);
  }
  const unlisted = { ...locked, 'm0148_request_attention.rs': migrationDigest('ALTER TABLE example ADD attention text;') };
  assert.match(checkMigrationSources(sources, locked, unlisted).join('\n'), /m0148_request_attention.rs: an existing migration lock cannot change or disappear/);
  assert.match(checkMigrationSources(sources, locked, { ...locked, [baseline]: migrationDigest('other') }).join('\n'), /m0146_current_schema_baseline.sql: an existing migration lock cannot change or disappear/);
});

test('the CLI rejects relocked migrations on both Scope and GitHub histories', () => {
  const root = mkdtempSync(join(tmpdir(), 'scope-migration-lock-'));
  const directory = join(root, 'crates/scope-postgres/src/migrations');
  const script = fileURLToPath(new URL('./check-migration-immutability.mjs', import.meta.url));
  try {
    mkdirSync(directory, { recursive: true });
    const writeLock = (entries) => writeFileSync(join(directory, 'sources.lock.json'), JSON.stringify(entries));
    const git = (args) => execFileSync('git', args, { cwd: root, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] });
    const commit = (message) => {
      git(['add', '.']);
      git(['-c', 'user.name=Fixture', '-c', 'user.email=fixture@scope.test', 'commit', '-m', message]);
    };
    const run = () => spawnSync(process.execPath, [script], { cwd: root, encoding: 'utf8' });
    git(['init']);
    writeFileSync(join(directory, baseline), original);
    writeLock({ [baseline]: locked[baseline] });
    commit('Shared baseline');
    const shared = git(['rev-parse', 'HEAD']).trim();
    const missingMain = run();
    assert.equal(missingMain.status, 1);
    assert.match(missingMain.stderr, /Cannot compare migration locks/);
    for (const remote of ['origin', 'scope']) {
      git(['checkout', '--detach', shared]);
      for (const [path, contents] of Object.entries(sources)) writeFileSync(join(directory, path), contents);
      writeLock(locked);
      commit(`Freeze migration sources on ${remote}`);
      git(['update-ref', `refs/remotes/${remote}/main`, 'HEAD']);
      assert.equal(run().status, 0);
      writeFileSync(join(directory, name), 'changed');
      writeLock({ ...locked, [name]: migrationDigest('changed') });
      commit('Edit a locked migration');
      const relocked = run();
      assert.equal(relocked.status, 1, remote);
      assert.match(relocked.stderr, /existing migration lock cannot change/);
    }
    const origin = git(['rev-parse', 'refs/remotes/origin/main']).trim();
    git(['update-ref', '-d', 'refs/remotes/origin/main']);
    assert.match(run().stderr, /existing migration lock cannot change/);
    git(['update-ref', 'refs/remotes/origin/main', origin]);
    git(['update-ref', 'refs/remotes/scope/main', 'HEAD']);
    git(['-c', 'user.name=Fixture', '-c', 'user.email=fixture@scope.test', 'merge', '--no-edit', '-s', 'ours', origin]);
    assert.match(run().stderr, /existing migration lock cannot change/);
    git(['update-ref', 'refs/remotes/scope/main', 'HEAD']);
    assert.match(run().stderr, /existing migration lock cannot change/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});
