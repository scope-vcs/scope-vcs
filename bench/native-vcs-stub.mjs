import { randomBytes } from 'node:crypto';
import { createServer } from 'node:http';

import {
  MAX_WANTED_OBJECTS, NATIVE_PROTOCOL_VERSION, OBJECT_FRAMES_VERSION_HEADER, OBJECT_FRAMES_VERSION_V2,
  UPLOAD_CONTENT_TYPE, blobId, chunkedManifestRoot, decodeObjectFrames, decodeUpload, encodeManifest,
  encodeObjectFrames, manifestId,
} from './native-vcs-objects.mjs';

const INLINE_LIMIT = 262_144;
const VIEWS = { private: ['private', 'public'], public: ['public'] };
const USERS = {
  'owner-token': { id: 'owner', main: ['private', 'public'] },
  'member-token': { id: 'member', main: ['public'] },
};
const ANONYMOUS = { id: 'anonymous', main: [] };
const ANONYMOUS_READS = new Set(['open', 'sync', 'objects', 'slabs']);

function parseInput(contentType, bytes) {
  if (!contentType?.startsWith(UPLOAD_CONTENT_TYPE)) return JSON.parse(bytes.toString());
  try {
    const { metadata, objects } = decodeUpload(bytes);
    const uploaded = objects.map(({ id, bytes: raw }) => ({ object_id: id, bytes: raw.toString('base64') }));
    return { ...metadata, uploaded_objects: [...(metadata.uploaded_objects || []), ...uploaded] };
  } catch (error) {
    throw new HttpError(400, `invalid native VCS request: ${error.message}`);
  }
}

export function stubZone(path) {
  return path.startsWith('/secret/') ? 'private' : 'public';
}

export function isCanonicalPath(path) {
  return typeof path === 'string' && path.startsWith('/') && path.length > 1 && !path.endsWith('/')
    && !/[\0\\]/.test(path)
    && path.slice(1).split('/').every((segment) => segment && segment !== '.' && segment !== '..');
}

function hidesPrivateDescendant(path) {
  return '/secret/'.startsWith(`${path.toLowerCase()}/`);
}

class HttpError extends Error {
  constructor(status, message) { super(message); this.status = status; }
}

export class NativeVcsStub {
  constructor(options = {}) {
    this.options = options;
    this.zones = Object.fromEntries(['private', 'public'].map((zone) => [zone, { seq: 0, deltas: [], files: new Map(), objects: new Map() }]));
    this.slabs = new Map();
    this.tickets = new Map();
    this.changes = [];
    this.requests = [];
    this.openConflicts = options.openConflicts ?? 0;
    this.openPageEntries = [];
    this.incarnationId = `inc_${randomBytes(8).toString('hex')}`;
  }

  async listen() {
    this.server = createServer((request, response) => this.#handle(request, response));
    await new Promise((resolveListen) => this.server.listen(0, '127.0.0.1', resolveListen));
    return `http://127.0.0.1:${this.server.address().port}`;
  }

  close() {
    return new Promise((resolveClose) => this.server.close(resolveClose));
  }

  async #handle(request, response) {
    const chunks = [];
    for await (const chunk of request) chunks.push(chunk);
    const match = /^\/vcs\/v1\/([^/]+)\/([^/]+)\/([^/]+)\/(.+)$/.exec(new URL(request.url, 'http://stub').pathname);
    let status = 200;
    let body;
    try {
      if (!match || !VIEWS[match[1]]) throw new HttpError(404, 'not found');
      const [action, zone, slabId] = match[4].split('/');
      const view = match[1];
      const user = USERS[(request.headers.authorization || '').replace(/^Bearer /, '')]
        ?? (view === 'public' && ANONYMOUS_READS.has(action) ? ANONYMOUS : null);
      if (!user) throw new HttpError(401, 'Scope credentials required');
      if (user.id !== 'owner' && view !== 'public') throw new HttpError(404, 'view not found');
      const input = chunks.length ? parseInput(request.headers['content-type'], Buffer.concat(chunks)) : null;
      this.requests.push({ action, view, user: user.id });
      if (action === 'open') body = this.open(view, input);
      else if (action === 'sync') body = this.sync(view, input);
      else if (action === 'prepare') body = this.prepare(view, user, input);
      else if (action === 'apply') body = this.apply(view, user, input);
      else if (action === 'merge') body = this.merge(view, user, input);
      else if (action === 'slabs') body = this.slab(view, decodeURIComponent(zone), decodeURIComponent(slabId));
      else if (action === 'objects') body = this.objects(view, input);
      else throw new HttpError(404, 'not found');
    } catch (error) {
      status = error.status || 500;
      body = { error: error.message };
    }
    if (Buffer.isBuffer(body)) {
      const v2 = request.headers[OBJECT_FRAMES_VERSION_HEADER] === String(OBJECT_FRAMES_VERSION_V2);
      response.writeHead(status, { 'content-type': 'application/octet-stream' });
      response.end(v2 ? encodeObjectFrames(decodeObjectFrames(body), OBJECT_FRAMES_VERSION_V2) : body);
      return;
    }
    response.writeHead(status, { 'content-type': 'application/json' });
    response.end(JSON.stringify(body));
  }

  frontier(view) {
    return Object.fromEntries(VIEWS[view].map((zone) => [zone, this.zones[zone].seq]));
  }

  latestChange(view) {
    return [...this.changes].reverse().find((change) => change.zones.some((zone) => VIEWS[view].includes(zone)))?.id ?? null;
  }

  open(view, input) {
    const zones = VIEWS[view].filter((zone) => this.zones[zone].seq > 0);
    if (this.options.openChunkEntries && input.max_manifest_entries) return this.#openPage(view, zones, input);
    const manifests = Object.fromEntries(zones.map((zone) => [zone, encodeManifest([...this.zones[zone].files.values()])]));
    return {
      protocol_version: this.options.protocolVersion ?? NATIVE_PROTOCOL_VERSION, repo_id: 'stub', incarnation_id: this.incarnationId,
      view, change_id: this.latestChange(view),
      zones: zones.map((zone) => ({ zone, head_seq: this.zones[zone].seq, manifest_id: manifestId(manifests[zone]) })),
      inline_manifests: Object.fromEntries(Object.entries(manifests).map(([zone, bytes]) => [zone, bytes.toString('base64')])),
      published_slabs: input.include_history ? this.#slabsIn(view) : [],
    };
  }

  #openPage(view, zones, input) {
    if (input.manifest_cursor && this.openConflicts > 0) {
      this.openConflicts -= 1;
      throw new HttpError(409, 'the zone manifest changed while it was being read; open again');
    }
    this.openPageEntries.push(input.max_manifest_entries);
    const size = this.options.openChunkEntries;
    const chunks = [];
    const summaries = zones.map((zone) => {
      const entries = [...this.zones[zone].files.values()].sort((left, right) => (left.path < right.path ? -1 : 1));
      const ids = [];
      for (let start = 0; start === 0 || start < entries.length; start += size) {
        const bytes = encodeManifest(entries.slice(start, start + size));
        ids.push(manifestId(bytes));
        chunks.push({ zone, index: ids.length - 1, bytes: bytes.toString('base64') });
      }
      return { zone, head_seq: this.zones[zone].seq, manifest_id: chunkedManifestRoot(ids) };
    });
    const start = Number(input.manifest_cursor ?? 0);
    const page = chunks.slice(start, start + 1);
    return {
      protocol_version: NATIVE_PROTOCOL_VERSION, repo_id: 'stub', incarnation_id: this.incarnationId,
      view, change_id: this.latestChange(view), zones: summaries, inline_manifests: {},
      published_slabs: input.include_history && start === 0 ? this.#slabsIn(view) : [],
      manifest_chunks: page,
      ...(start + 1 < chunks.length ? { next_manifest_cursor: String(start + 1) } : {}),
    };
  }

  #slabsIn(view, ids = null) {
    return [...this.slabs.values()]
      .filter((slab) => VIEWS[view].includes(slab.zone) && (!ids || ids.has(slab.slab_id)))
      .map(({ zone, slab_id: slabId, min_seq: minSeq, max_seq: maxSeq, compressed_bytes: bytes }) => ({ zone, slab_id: slabId, min_seq: minSeq, max_seq: maxSeq, compressed_bytes: bytes }));
  }

  sync(view, input) {
    const deltas = {};
    const objects = [];
    const slabIds = new Set();
    for (const zone of VIEWS[view]) {
      const known = input.frontier?.[zone] ?? 0;
      if (known > this.zones[zone].seq) throw new HttpError(409, 'client frontier is ahead');
      if (known === this.zones[zone].seq) continue;
      deltas[zone] = this.zones[zone].deltas.filter((delta) => delta.zone_seq > known);
      if (!input.include_objects) continue;
      for (const op of deltas[zone].flatMap((delta) => delta.ops).filter((entry) => entry.op === 'upsert')) {
        const stored = this.zones[zone].objects.get(op.object_id);
        if (stored?.slabId) slabIds.add(stored.slabId);
        else if (stored && !objects.some((object) => object.zone === zone && object.id === op.object_id)) {
          objects.push({ zone, id: op.object_id, bytes: stored.bytes.toString('base64') });
        }
      }
    }
    return {
      incarnation_id: this.incarnationId, change_id: this.latestChange(view), frontier: this.frontier(view), deltas, objects,
      published_slabs: this.#slabsIn(view, slabIds),
    };
  }

  slab(view, zone, slabId) {
    const slab = this.slabs.get(slabId);
    if (!VIEWS[view].includes(zone) || !slab || slab.zone !== zone) throw new HttpError(404, 'slab not found');
    return encodeObjectFrames(slab.ids.map((id) => ({ id, bytes: this.zones[zone].objects.get(id).bytes })));
  }

  objects(view, input) {
    const ids = [...new Set(input?.object_ids || [])];
    if (ids.length > MAX_WANTED_OBJECTS) throw new HttpError(400, `a native object fetch can request at most ${MAX_WANTED_OBJECTS} objects`);
    const zones = this.options.leakObjects ? Object.keys(this.zones) : VIEWS[view];
    const found = new Map();
    for (const zone of zones) {
      for (const id of ids) {
        const stored = this.zones[zone].objects.get(id);
        if (stored && !found.has(id)) found.set(id, stored.bytes);
      }
    }
    return encodeObjectFrames([...found].sort(([left], [right]) => (left < right ? -1 : 1)).map(([id, bytes]) => ({ id, bytes })));
  }

  #zoneOps(view, ops) {
    if (!ops?.length) throw new HttpError(400, 'a change needs at least one operation');
    const grouped = {};
    for (const op of ops) {
      if (!this.options.lenientPaths && !isCanonicalPath(op.path)) throw new HttpError(400, `${op.path} is not a canonical repository file path`);
      const name = op.path.split('/').at(-1);
      if (op.path.startsWith('/.scope/') || ['AGENTS.md', 'CLAUDE.md'].includes(name)) {
        throw new HttpError(400, `path ${op.path} is maintainer-controlled`);
      }
      const zone = stubZone(op.path);
      if (!VIEWS[view].includes(zone)) {
        const exists = this.options.existenceOracle && this.zones[zone].files.has(op.path);
        throw new HttpError(400, exists ? `path ${op.path} already exists in another zone` : `path ${op.path} is outside this view`);
      }
      if (view !== 'private' && op.op === 'upsert' && hidesPrivateDescendant(op.path)) {
        const exists = this.options.overlapOracle && [...this.zones.private.files.keys()].some((path) => path.startsWith(`${op.path}/`));
        throw new HttpError(400, exists ? `path ${op.path} would hide private files` : `path ${op.path} is outside this view`);
      }
      (grouped[zone] ||= []).push(op);
    }
    return grouped;
  }

  #present(zone, id) {
    const zones = this.options.leakDedup ? Object.keys(this.zones) : [zone];
    return zones.some((name) => this.zones[name].objects.has(id));
  }

  prepare(view, user, input) {
    if (!user.main.includes(view)) throw new HttpError(403, 'cannot write through this view');
    const grouped = this.#zoneOps(view, input.ops);
    const missing = new Set();
    for (const [zone, ops] of Object.entries(grouped)) {
      for (const op of ops) if (op.op === 'upsert' && !this.#present(zone, op.object_id)) missing.add(op.object_id);
    }
    const ticketId = `vcs_ticket_${randomBytes(8).toString('hex')}`;
    this.tickets.set(ticketId, { view, user: user.id, seqs: Object.fromEntries(Object.keys(grouped).map((zone) => [zone, this.zones[zone].seq])) });
    return { ticket_id: ticketId, missing_object_ids: [...missing], expires_at_unix: Math.floor(Date.now() / 1000) + 900 };
  }

  #verifiedUploads(view, grouped, uploads = []) {
    const byId = new Map();
    for (const upload of uploads) {
      const bytes = Buffer.from(upload.bytes, 'base64');
      if (blobId(bytes) !== upload.object_id) throw new HttpError(400, `uploaded object ${upload.object_id} does not match its content`);
      byId.set(upload.object_id, bytes);
    }
    const store = {};
    for (const [zone, ops] of Object.entries(grouped)) {
      for (const op of ops.filter((entry) => entry.op === 'upsert')) {
        if (this.zones[zone].objects.has(op.object_id)) continue;
        const bytes = byId.get(op.object_id);
        if (!bytes) throw new HttpError(400, `object ${op.object_id} must be uploaded with this change`);
        (store[zone] ||= new Map()).set(op.object_id, bytes);
      }
    }
    return store;
  }

  #commit(view, user, grouped, store, message) {
    const id = randomBytes(16).toString('hex');
    const committedZones = {};
    const total = Object.values(store).flatMap((objects) => [...objects.values()]).reduce((sum, bytes) => sum + bytes.length, 0);
    for (const [zone, ops] of Object.entries(grouped)) {
      const state = this.zones[zone];
      const seq = state.seq + 1;
      const slabId = total > INLINE_LIMIT && store[zone] ? randomBytes(16).toString('hex') : null;
      for (const [objectId, bytes] of store[zone] || []) state.objects.set(objectId, { bytes, slabId });
      if (slabId) this.slabs.set(slabId, { zone, slab_id: slabId, min_seq: seq, max_seq: seq, compressed_bytes: total, ids: [...store[zone].keys()] });
      for (const op of ops) {
        if (op.op === 'delete') state.files.delete(op.path);
        else state.files.set(op.path, { path: op.path, mode: op.mode, objectId: op.object_id, sizeBytes: op.size_bytes });
      }
      state.deltas.push({ zone_seq: seq, change_id: id, parent_seq: state.seq, author_id: user.id, message, occurred_at_unix: 0, ops: [...ops].sort((left, right) => (left.path < right.path ? -1 : 1)) });
      committedZones[zone] = { parent_seq: state.seq, zone_seq: seq };
      state.seq = seq;
    }
    this.changes.push({ id, zones: Object.keys(grouped) });
    return {
      change_id: id, frontier: this.frontier(view), committed_zones: committedZones, merged_paths: Object.values(grouped).flat().length,
    };
  }

  apply(view, user, input) {
    if (!user.main.includes(view)) throw new HttpError(403, 'cannot write through this view');
    const grouped = this.#zoneOps(view, input.ops);
    const ticket = this.tickets.get(input.ticket_id);
    if (!ticket || ticket.view !== view || ticket.user !== user.id) throw new HttpError(404, 'upload ticket not found');
    const store = this.#verifiedUploads(view, grouped, input.uploaded_objects);
    if (Object.entries(ticket.seqs).some(([zone, seq]) => this.zones[zone].seq !== seq)) throw new HttpError(409, 'zone moved; prepare again');
    this.tickets.delete(input.ticket_id);
    return this.#commit(view, user, grouped, store, input.message);
  }

  merge(view, user, input) {
    if (!user.main.includes(view)) throw new HttpError(403, 'cannot write through this view');
    const grouped = this.#zoneOps(view, input.request_ops);
    const store = this.#verifiedUploads(view, grouped, input.uploaded_objects);
    const { committed_zones: _committed, ...landed } = this.#commit(view, user, grouped, store, input.message);
    return { ...landed, conflicts: [] };
  }
}
