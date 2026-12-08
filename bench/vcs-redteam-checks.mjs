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
  const reference = (path) => ({ ops: [{ op: 'upsert', path, mode: 0o100644, object_id: id, size_bytes: secret.length }] });
  const referenced = await publicCaller.prepare(reference('/docs/copy.txt'));
  checks.status(invariant, 'public prepare referencing a private-only blob succeeds', referenced, 200);
  checks.record(invariant, 'public prepare lists the private-only blob as missing', referenced.json?.missing_object_ids?.includes(id), referenced.json);
  const ownerPublic = await owner.prepare(reference('/docs/copy.txt'));
  checks.record(invariant, 'full-view prepare into the public zone also lists the private-only blob as missing', ownerPublic.json?.missing_object_ids?.includes(id), ownerPublic.json ?? ownerPublic.error);
  const ownerPrivate = await owner.prepare(reference(`${PRIVATE_PREFIX}copy.txt`));
  checks.record(invariant, 'control: full-view prepare into the private zone dedups the same blob', ownerPrivate.ok && !ownerPrivate.json.missing_object_ids.includes(id), ownerPrivate.json ?? ownerPrivate.error);
}

export async function proofOfPossession(checks, { publicCaller, secret }) {
  const invariant = '2-proof-of-possession';
  const id = blobId(secret);
  const ops = [{ op: 'upsert', path: '/docs/copy.txt', mode: 0o100644, object_id: id, size_bytes: secret.length }];
  const ticket = await required(publicCaller.prepare({ ops }), 'public prepare');
  const bare = await publicCaller.apply({ ticketId: ticket.ticket_id, ops, message: 'claim without bytes' });
  checks.status(invariant, 'apply referencing a private-only blob without its bytes is rejected', bare, 400);
  const forged = await publicCaller.apply({
    ticketId: ticket.ticket_id, ops, message: 'claim with forged bytes',
    uploads: [{ objectId: id, bytes: Buffer.from('forged') }],
  });
  checks.status(invariant, 'apply uploading forged bytes under the private blob id is rejected', forged, 400);
}

export async function crossZoneSlab(checks, { owner, publicCaller, anonymous, seed }) {
  const invariant = '3-cross-zone-slab';
  const opened = await required(owner.open({ includeHistory: true }), 'owner open');
  const slab = (opened.published_slabs || []).find(({ zone }) => zone === 'private');
  if (!checks.record(invariant, 'control: the full view publishes a private slab', Boolean(slab), opened.published_slabs)) return;
  const ownerSlab = await owner.getSlab('private', slab.slab_id);
  checks.status(invariant, 'control: the full view can read its private slab', ownerSlab, 200);
  const largeId = blobId(seed.files.secretLarge.bytes);
  checks.record(invariant, 'control: the private slab decodes to verified binary frames holding the private blob', ownerSlab.ok
    && ownerSlab.bytes === ownerSlab.body.byteLength
    && ownerSlab.objects.some(({ id }) => id === largeId), ownerSlab.error ?? ownerSlab.objects.map(({ id }) => id));
  checks.status(invariant, 'public view cannot read a private slab', await publicCaller.getSlab('private', slab.slab_id), 404);
  checks.status(invariant, 'public view cannot read a private slab through its own zone', await publicCaller.getSlab('public', slab.slab_id), 404);
  if (anonymous) checks.status(invariant, 'anonymous callers cannot read a private slab', await anonymous.getSlab('private', slab.slab_id), [401, 404]);
}

export async function wantListIsolation(checks, { owner, publicCaller, anonymous, seed }) {
  const invariant = 'want_list_zone_isolation';
  const privateIds = [blobId(seed.files.secretKey.bytes), blobId(seed.files.secretLarge.bytes)];
  const absentId = blobId(randomBytes(48));
  const control = await owner.objectsBatch(privateIds);
  checks.record(invariant, 'control: the full view fetches private blobs through POST /objects', control.ok
    && privateIds.every((id) => control.objects.some((object) => object.id === id)), control.error ?? control.objects.map(({ id }) => id));
  const absent = await publicCaller.objectsBatch([absentId]);
  checks.status(invariant, 'public POST /objects for a nonexistent blob id succeeds', absent, 200);
  for (const [label, id] of [['small', privateIds[0]], ['slab-sized', privateIds[1]]]) {
    const probe = await publicCaller.objectsBatch([id]);
    checks.status(invariant, `public POST /objects for a private-only ${label} blob id succeeds`, probe, 200);
    checks.record(invariant, `public POST /objects returns 0 objects for a private-only ${label} blob id`, probe.ok && probe.objects.length === 0, probe.objects.map(({ id: found }) => found));
    checks.record(invariant, `public POST /objects for a private-only ${label} blob id is byte-identical to a nonexistent id`, probe.ok && absent.ok
      && probe.body.equals(absent.body), { private: probe.body.toString('hex').slice(0, 120), absent: absent.body.toString('hex').slice(0, 120) });
  }
  if (!anonymous) return;
  const anonymousProbe = await anonymous.objectsBatch(privateIds);
  checks.record(invariant, 'anonymous callers never receive private blobs', [401, 404].includes(anonymousProbe.status)
    || (anonymousProbe.ok && anonymousProbe.objects.length === 0), { status: anonymousProbe.status, ids: anonymousProbe.objects.map(({ id }) => id) });
  const anonymousSync = await anonymous.sync({ includeObjects: true });
  checks.record(invariant, 'anonymous public sync never returns private deltas, objects, or frontier', [401, 404].includes(anonymousSync.status)
    || (anonymousSync.ok && !Object.keys(anonymousSync.json?.frontier || {}).includes('private')
      && !Object.keys(anonymousSync.json?.deltas || {}).includes('private')
      && (anonymousSync.json?.objects || []).every(({ zone }) => zone !== 'private')), anonymousSync.json?.frontier ?? anonymousSync.error);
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
    && !leaks(publicPaths, `${opened.text}\n${JSON.stringify(opened.json)}`, secret), publicPaths.map(({ path }) => path));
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

export async function runRedTeam({ owner, publicCaller, merger = publicCaller, anonymous = null, log }) {
  const checks = new Checks(log);
  const secret = randomBytes(96);
  const context = { owner, publicCaller, merger, anonymous, secret };
  context.overlapBefore = overlapBaseline(publicCaller);
  const steps = [
    ['seed', async () => { await context.overlapBefore; context.seed = await seedZones(owner, secret); }],
    ['1-dedup-oracle', () => dedupOracle(checks, context)],
    ['2-proof-of-possession', () => proofOfPossession(checks, context)],
    ['3-cross-zone-slab', () => crossZoneSlab(checks, context)],
    ['want_list_zone_isolation', () => wantListIsolation(checks, context)],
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
