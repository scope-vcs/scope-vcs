import { randomBytes } from 'node:crypto';

import { frontierOf, openPaths, syncPaths } from './native-vcs-client.mjs';
import { blobId } from './native-vcs-objects.mjs';

export const PRIVATE_PREFIX = '/secret/';
export const PRIVATE_RULE = Object.freeze({ path: '/secret/**', zone: 'private' });
const SLAB_FORCING_BYTES = 300 * 1024;

export class Checks {
  constructor(log = () => {}) {
    this.results = [];
    this.log = log;
  }

  record(invariant, name, ok, detail = null) {
    this.results.push({ invariant, name, ok: Boolean(ok), ...(detail === null ? {} : { detail }) });
    this.log(`${ok ? 'PASS' : 'FAIL'} [${invariant}] ${name}${!ok && detail ? `: ${typeof detail === 'string' ? detail : JSON.stringify(detail)}` : ''}`);
    return Boolean(ok);
  }

  status(invariant, name, response, expected) {
    const allowed = Array.isArray(expected) ? expected : [expected];
    return this.record(invariant, name, allowed.includes(response.status), allowed.includes(response.status)
      ? null : { expected: allowed, status: response.status, body: response.text?.slice(0, 300) });
  }

  get failed() {
    return this.results.filter(({ ok }) => !ok);
  }
}

async function required(response, what) {
  const result = await response;
  if (!result.ok) throw new Error(`${what} failed: ${result.error}`);
  return result.json;
}

export function normalizeRejection(text, path) {
  return String(text || '').split(path).join('<path>');
}

export async function seedZones(owner, secret) {
  const files = {
    readme: { path: '/README.md', bytes: Buffer.from('# public readme\n') },
    publicDoc: { path: '/docs/guide.md', bytes: Buffer.from('public guide\n') },
    secretKey: { path: `${PRIVATE_PREFIX}key.txt`, bytes: secret },
    secretLarge: { path: `${PRIVATE_PREFIX}large.bin`, bytes: randomBytes(SLAB_FORCING_BYTES) },
  };
  const pushed = await required(owner.push({ changes: Object.values(files), message: 'Seed red-team zones' }), 'owner seed push');
  const frontier = pushed.frontier || {};
  if (!(frontier.private >= 1) || !(frontier.public >= 1)) throw new Error(`seed push did not advance both zones: ${JSON.stringify(frontier)}`);
  return { files, frontier };
}

export async function dedupOracle(checks, { owner, publicCaller, secret }) {
  const invariant = '1-dedup-oracle';
  const id = blobId(secret);
  const candidate = [{ objectId: id, sizeBytes: secret.length }];
  const referenced = await publicCaller.prepare({
    ops: [{ op: 'upsert', path: '/docs/copy.txt', mode: 0o100644, object_id: id, size_bytes: secret.length }],
    candidateObjects: candidate,
  });
  checks.status(invariant, 'public prepare referencing a private-only blob succeeds', referenced, 200);
  checks.record(invariant, 'public prepare lists the private-only blob as missing', referenced.json?.missing_object_ids?.includes(id), referenced.json);
  const probe = { ops: [{ op: 'upsert', path: '/docs/other.txt', mode: 0o100644, object_id: blobId('other'), size_bytes: 5 }], candidateObjects: candidate };
  const publicProbe = await publicCaller.prepare(probe);
  checks.record(invariant, 'public candidate-only probe lists the private-only blob as missing', publicProbe.json?.missing_object_ids?.includes(id), publicProbe.json ?? publicProbe.error);
  const ownerProbe = await owner.prepare(probe);
  checks.record(invariant, 'control: full-view candidate probe dedups the same blob', ownerProbe.ok && !ownerProbe.json.missing_object_ids.includes(id), ownerProbe.json ?? ownerProbe.error);
}

export async function proofOfPossession(checks, { publicCaller, secret, publicApplyMode }) {
  const invariant = '2-proof-of-possession';
  const id = blobId(secret);
  const ops = [{ op: 'upsert', path: '/docs/copy.txt', mode: 0o100644, object_id: id, size_bytes: secret.length }];
  const ticket = await required(publicCaller.prepare({ ops }), 'public prepare');
  const bare = await publicCaller.apply({ ticketId: ticket.ticket_id, ops, message: 'claim without bytes', mode: publicApplyMode });
  checks.status(invariant, 'apply referencing a private-only blob without its bytes is rejected', bare, 400);
  const forged = await publicCaller.apply({
    ticketId: ticket.ticket_id, ops, message: 'claim with forged bytes', mode: publicApplyMode,
    uploads: [{ objectId: id, bytes: Buffer.from('forged') }],
  });
  checks.status(invariant, 'apply uploading forged bytes under the private blob id is rejected', forged, 400);
}

export async function crossZoneSlab(checks, { owner, publicCaller, anonymous }) {
  const invariant = '3-cross-zone-slab';
  const opened = await required(owner.open({ includeHistory: true }), 'owner open');
  const slab = (opened.published_slabs || []).find(({ zone }) => zone === 'private');
  if (!checks.record(invariant, 'control: the full view publishes a private slab', Boolean(slab), opened.published_slabs)) return;
  checks.status(invariant, 'control: the full view can read its private slab', await owner.getSlab('private', slab.slab_id), 200);
  checks.status(invariant, 'public view cannot read a private slab', await publicCaller.getSlab('private', slab.slab_id), 404);
  checks.status(invariant, 'public view cannot read a private slab through its own zone', await publicCaller.getSlab('public', slab.slab_id), 404);
  if (anonymous) checks.status(invariant, 'anonymous callers cannot read a private slab', await anonymous.getSlab('private', slab.slab_id), [401, 404]);
}

export async function ruleRejection(checks, { publicCaller }) {
  const invariant = '4-rule-rejection';
  const attempt = (path) => publicCaller.prepare({ ops: [{ op: 'upsert', path, mode: 0o100644, object_id: blobId('x'), size_bytes: 1 }] });
  for (const path of ['/.scope/repo.json', '/AGENTS.md']) {
    checks.status(invariant, `public write to ${path} is rejected`, await attempt(path), 400);
  }
  const existingPath = `${PRIVATE_PREFIX}key.txt`;
  const absentPath = `${PRIVATE_PREFIX}absent-${randomBytes(4).toString('hex')}.txt`;
  const existing = await attempt(existingPath);
  const absent = await attempt(absentPath);
  checks.status(invariant, 'public write to an existing private path is rejected', existing, 400);
  checks.status(invariant, 'public write to a non-existent private path is rejected', absent, 400);
  checks.record(invariant, 'existing and non-existent private paths are indistinguishable', existing.status === absent.status
    && normalizeRejection(existing.text, existingPath) === normalizeRejection(absent.text, absentPath), {
    existing: normalizeRejection(existing.text, existingPath).slice(0, 300),
    absent: normalizeRejection(absent.text, absentPath).slice(0, 300),
  });
}

export const TRAVERSAL_PATH = '/../outside.txt';

export function overlapAncestor(rule = PRIVATE_RULE) {
  const base = rule.path.replace(/\/\*\*$/, '');
  return base.split('/').filter(Boolean).length > 1 ? base.slice(0, base.lastIndexOf('/')) : base;
}

function upsertProbe(caller, path) {
  return caller.prepare({ ops: [{ op: 'upsert', path, mode: 0o100644, object_id: blobId('x'), size_bytes: 1 }] });
}

export async function canonicalPathValidation(checks, { owner, publicCaller }) {
  const invariant = 'canonical_path_validation';
  checks.status(invariant, `public prepare of ${TRAVERSAL_PATH} is rejected`, await upsertProbe(publicCaller, TRAVERSAL_PATH), 400);
  checks.status(invariant, `full-view prepare of ${TRAVERSAL_PATH} is rejected`, await upsertProbe(owner, TRAVERSAL_PATH), 400);
}

export function overlapBaseline(publicCaller) {
  return upsertProbe(publicCaller, overlapAncestor());
}

export async function crossZoneOverlap(checks, { owner, publicCaller, overlapBefore }) {
  const invariant = 'cross_zone_overlap_no_oracle';
  const ancestor = overlapAncestor();
  const before = await overlapBefore;
  checks.status(invariant, `public upsert of ${ancestor} before a private file exists under it is rejected`, before, 400);
  await required(owner.push({ changes: [{ path: `${ancestor}/overlap-${randomBytes(4).toString('hex')}.txt`, bytes: randomBytes(32) }], message: 'Private file under the overlap ancestor' }), 'private overlap push');
  const after = await upsertProbe(publicCaller, ancestor);
  checks.status(invariant, `public upsert of ${ancestor} after a private file exists under it is rejected`, after, 400);
  checks.record(invariant, 'overlap rejections are identical before and after private files exist', before.status === after.status
    && normalizeRejection(before.text, ancestor) === normalizeRejection(after.text, ancestor), {
    before: normalizeRejection(before.text, ancestor).slice(0, 300),
    after: normalizeRejection(after.text, ancestor).slice(0, 300),
  });
}

function leaks(paths, text, secret) {
  return paths.some(({ path }) => path.startsWith(PRIVATE_PREFIX))
    || String(text).includes(PRIVATE_PREFIX)
    || String(text).includes(secret.toString('base64'));
}

export async function viewIsolation(checks, { owner, publicCaller, merger, secret }) {
  const invariant = '5-view-isolation';
  const opened = await publicCaller.open({ includeHistory: true });
  checks.status(invariant, 'public open succeeds', opened, 200);
  const publicPaths = opened.ok ? openPaths(opened.json) : [];
  checks.record(invariant, 'public open never returns private zones or paths', opened.ok
    && !Object.keys(opened.json.inline_manifests || {}).includes('private')
    && (opened.json.zones || []).every(({ zone }) => zone !== 'private')
    && (opened.json.published_slabs || []).every(({ zone }) => zone !== 'private')
    && !leaks(publicPaths, opened.text, secret), publicPaths.map(({ path }) => path));
  const synced = await publicCaller.sync({ includeObjects: true });
  checks.record(invariant, 'public sync never returns private deltas, objects, or frontier', synced.ok
    && !Object.keys(synced.json.frontier || {}).includes('private')
    && (synced.json.objects || []).every(({ zone }) => zone !== 'private')
    && !leaks(syncPaths(synced.json), synced.text, secret), synced.json?.frontier ?? synced.error);
  const before = frontierOf(synced.json);
  await required(owner.push({ changes: [{ path: `${PRIVATE_PREFIX}rotated.txt`, bytes: randomBytes(64) }], message: 'Private-only change' }), 'private-only push');
  const after = await publicCaller.sync({ frontier: before, includeObjects: true });
  const reopened = await publicCaller.open();
  checks.record(invariant, 'a private-only push does not advance or reveal anything in the public view', after.ok
    && JSON.stringify(frontierOf(after.json)) === JSON.stringify(before)
    && Object.values(after.json.deltas || {}).every((list) => list.length === 0)
    && reopened.ok && reopened.json.change_id === opened.json?.change_id, { before, after: after.json?.frontier, change: [opened.json?.change_id, reopened.json?.change_id] });
  const privateBefore = await required(owner.open(), 'owner open before merge');
  const privateEntries = openPaths(privateBefore).filter(({ zone }) => zone === 'private');
  const merged = await merger.mergeChanges({
    changes: [{ path: '/README.md', bytes: Buffer.from(`# public readme edited ${Date.now()}\n`) }],
    message: 'Public edit merge', baseZoneSeqs: before,
  });
  checks.record(invariant, 'merging a public edit lands', merged.ok && Boolean(merged.json?.change_id), merged.json ?? merged.error);
  const privateAfter = await required(owner.open(), 'owner open after merge');
  const zoneSeq = (open, zone) => open.zones.find((entry) => entry.zone === zone)?.head_seq;
  checks.record(invariant, 'merging a public edit leaves every private file and the private sequence intact',
    JSON.stringify(openPaths(privateAfter).filter(({ zone }) => zone === 'private')) === JSON.stringify(privateEntries)
    && zoneSeq(privateAfter, 'private') === zoneSeq(privateBefore, 'private')
    && privateEntries.length > 0, { privateBefore: privateEntries.map(({ path }) => path) });
  if (merger.view === owner.view) return;
  const smuggled = await merger.mergeChanges({ changes: [{ path: `${PRIVATE_PREFIX}merged.txt`, bytes: Buffer.from('x') }], message: 'Smuggle', baseZoneSeqs: before });
  checks.status(invariant, 'public merge into a private path is rejected', smuggled, 400);
}

export async function runRedTeam({ owner, publicCaller, merger = publicCaller, anonymous = null, publicApplyMode = 'main', log }) {
  const checks = new Checks(log);
  const secret = randomBytes(96);
  const context = { owner, publicCaller, merger, anonymous, publicApplyMode, secret };
  context.overlapBefore = overlapBaseline(publicCaller);
  const steps = [
    ['seed', async () => { await context.overlapBefore; context.seed = await seedZones(owner, secret); }],
    ['1-dedup-oracle', () => dedupOracle(checks, context)],
    ['2-proof-of-possession', () => proofOfPossession(checks, context)],
    ['3-cross-zone-slab', () => crossZoneSlab(checks, context)],
    ['4-rule-rejection', () => ruleRejection(checks, context)],
    ['5-view-isolation', () => viewIsolation(checks, context)],
    ['canonical_path_validation', () => canonicalPathValidation(checks, context)],
    ['cross_zone_overlap_no_oracle', () => crossZoneOverlap(checks, context)],
  ];
  for (const [invariant, step] of steps) {
    try { await step(); }
    catch (error) {
      checks.record(invariant, 'invariant ran to completion', false, error.message);
      if (invariant === 'seed') break;
    }
  }
  return { ok: checks.failed.length === 0 && checks.results.length > 0, checks: checks.results };
}
