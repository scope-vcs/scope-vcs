import { randomBytes } from 'node:crypto';
import { performance } from 'node:perf_hooks';

import { nativeClient, nativeSample } from './native-load.mjs';
import { frontierOf, openPaths } from './native-vcs-client.mjs';
import { blobId } from './native-vcs-objects.mjs';

export function multiZoneFixture(repository, { config, access }) {
  const [owner, repo] = repository.split('/');
  const rule = config.files.rules.find(({ path, zone }) =>
    zone !== config.files.default && path.endsWith('/**') && path !== '/**');
  if (!rule || !access.can_push || !access.view) {
    throw new Error('SCOPE_LOAD_MULTI_ZONE_REPO needs a writable full view and a recursive rule outside the default zone');
  }
  return { owner, repo, native: { writeView: access.view }, secondRoot: rule.path.slice(0, -3) };
}

export async function runContention(name, context, fixture, endpointFor, runStaircase) {
  const { config } = context;
  const client = (key) => nativeClient(config, endpointFor(config, fixture, key), fixture, fixture.native.writeView);
  const before = await client().open();
  if (!before.ok) throw new Error(before.error);
  const base = frontierOf(before.json);
  const heads = { ...base };
  const sequences = new Map();
  const changes = new Set();
  const latest = new Map();
  const available = [];
  const errors = [];
  let slots = 0;
  let attempts = 0;
  const root = `/loadtest-${randomBytes(8).toString('hex')}`;
  const overlap = name === 'native-overlap';
  const maintenance = name === 'native-maintenance';
  const zones = name === 'native-multi-zone' ? 2 : 1;
  const push = async (_worker, _iteration, started = performance.now()) => {
    const slot = available.pop() ?? slots++;
    const id = ++attempts;
    const file = `${root}/${overlap ? 'shared' : slot}`;
    const edits = [
      { path: `${file}.txt`, bytes: Buffer.from(`${root} ${id}\n`) },
      { path: `${fixture.secondRoot || ''}${file}.bin`, bytes: randomBytes(maintenance ? 64 * 1024 : 32) },
    ];
    const expectedZoneSeqs = { ...heads };
    try {
      const result = await client(`${name}:${id}`).push({
        changes: edits, message: `${name} ${id}`, expectedZoneSeqs, expectedIncarnationId: before.json.incarnation_id,
      }, started);
      if (!result.ok) {
        const expectedConflict = overlap && result.stage === 'apply' && result.status === 409
          && /^zone \S+ moved to sequence \d+; sync and retry$/.test(result.json?.message);
        if (!expectedConflict && (result.status === 409 || result.status >= 500) && errors.length < 5) {
          errors.push(result.error);
        }
        return nativeSample(result, { expectedConflict });
      }
      const { change_id: changeId, committed_zones: committed } = result.json;
      const entries = Object.entries(committed);
      if (!changeId || changes.has(changeId) || entries.length !== zones) throw new Error('invalid change identity or zone count');
      changes.add(changeId);
      for (const [zone, { parent_seq: parent, zone_seq: seq }] of entries) {
        const seen = sequences.get(zone) || new Set();
        if (!Number.isSafeInteger(seq) || seq !== parent + 1 || seq <= (base[zone] ?? 0) || seen.has(seq)) {
          throw new Error(`invalid or duplicate sequence in ${zone}`);
        }
        if (overlap && parent !== expectedZoneSeqs[zone]) throw new Error('a stale overlapping push succeeded');
        seen.add(seq);
        sequences.set(zone, seen);
        heads[zone] = Math.max(heads[zone] ?? 0, seq);
      }
      const seq = entries[0][1].zone_seq;
      for (const { path, bytes } of edits) {
        if (!latest.has(path) || latest.get(path).seq < seq) latest.set(path, { seq, bytes });
      }
      return nativeSample(result, {
        logicalBytes: edits[0].bytes.length + edits[1].bytes.length,
        maintenanceBoundary: maintenance && seq % 64 === 0,
      });
    } catch (error) {
      if (errors.length < 5) errors.push(error.message);
      const durationMs = performance.now() - started;
      return { ok: false, durationMs, bytes: 0, error: error.message };
    } finally {
      available.push(slot);
    }
  };
  const workload = await runStaircase(name, context, push);
  const after = await client().open({ includeHistory: maintenance });
  if (!after.ok) throw new Error(after.error);
  const final = frontierOf(after.json);
  const paths = new Map(openPaths(after.json).map(({ path, objectId }) => [path, objectId]));
  if (before.json.incarnation_id !== after.json.incarnation_id) errors.push('repository was recreated');
  for (const [zone, seen] of sequences) {
    if (heads[zone] !== final[zone] || final[zone] !== (base[zone] ?? 0) + seen.size) errors.push(`sequence gap in ${zone}`);
  }
  for (const [path, { bytes }] of latest) {
    if (paths.get(path) !== blobId(bytes)) errors.push(`lost update at ${path}`);
  }
  if (!changes.size) errors.push('no successful commits');
  const verification = { base, final, commits: changes.size, paths: latest.size, errors };
  if (fixture.secondRoot) verification.retainedPrefixes = [root, fixture.secondRoot + root];
  if (maintenance) {
    verification.compactedSlabs = after.json.published_slabs.filter((slab) => slab.max_seq > (base[slab.zone] ?? 0)).length;
    if (!workload.stages.some((stage) => stage.maintenanceBoundaries) || !verification.compactedSlabs) {
      errors.push('no confirmed compaction of measured inline writes, increase the stage duration');
    }
  }
  if (errors.length) workload.status = 'failed';
  return { ...workload, repository: before.json.repo_id, verification };
}
