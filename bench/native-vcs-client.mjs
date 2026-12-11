import { performance } from 'node:perf_hooks';

import {
  MAX_WANTED_OBJECTS, NATIVE_PROTOCOL_VERSION, OBJECT_FRAMES_VERSION_HEADER, OBJECT_FRAMES_VERSION_V2,
  UPLOAD_CONTENT_TYPE, chunkedManifestRoot, decodeManifest, decodeObjectFrames, decodeWireObject,
  encodeManifest, encodeUpload, manifestId, stageChanges,
} from './native-vcs-objects.mjs';

export const MAIN_REF = 'main';
export const OBJECT_FETCH_BATCH_BYTES = 64 * 1024 * 1024;
export const OPEN_PAGE_ENTRIES = 8192;
const OPEN_ATTEMPTS = 3;

export function nativeVcsPath(view, owner, repo, action) {
  return `/vcs/v1/${encodeURIComponent(view)}/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}/${action}`;
}

export class NativeVcsClient {
  constructor({ apiUrl, token = null, owner, repo, view, timeoutMs = 90_000, fetchImpl = fetch }) {
    if (!apiUrl || !owner || !repo || !view) throw new Error('native VCS client needs apiUrl, owner, repo, and view');
    Object.assign(this, { apiUrl: apiUrl.replace(/\/$/, ''), token, owner, repo, view, timeoutMs, fetchImpl });
  }

  withView(view) {
    return new NativeVcsClient({ ...this, view });
  }

  path(action) {
    return nativeVcsPath(this.view, this.owner, this.repo, action);
  }

  async request(method, action, body = undefined, started = performance.now()) {
    const path = this.path(action);
    const headers = { accept: 'application/json' };
    if (this.token) headers.authorization = `Bearer ${this.token}`;
    const binary = Buffer.isBuffer(body);
    const payload = body === undefined || binary ? body : JSON.stringify(body);
    if (payload !== undefined) headers['content-type'] = binary ? UPLOAD_CONTENT_TYPE : 'application/json';
    try {
      const response = await this.fetchImpl(`${this.apiUrl}${path}`, {
        method, headers, body: payload, signal: AbortSignal.timeout(Math.max(1, Math.ceil(this.timeoutMs))),
      });
      const ttfbMs = performance.now() - started;
      const text = await response.text();
      let json = null;
      try { json = text ? JSON.parse(text) : null; } catch { json = null; }
      const durationMs = performance.now() - started;
      const detail = text.trim().replace(/\s+/g, ' ').slice(0, 500);
      return {
        ok: response.ok, status: response.status, json, text, ttfbMs, durationMs, completionMs: durationMs,
        bytes: Buffer.byteLength(text) + (payload ? Buffer.byteLength(payload) : 0),
        error: response.ok ? null : `${method} ${path}: HTTP ${response.status}${detail ? ` ${detail}` : ''}`,
      };
    } catch (error) {
      const durationMs = performance.now() - started;
      return {
        ok: false, status: null, json: null, text: '', ttfbMs: durationMs, durationMs, completionMs: durationMs,
        bytes: 0, error: `${method} ${path}: ${error?.message || error}`,
      };
    }
  }

  async openPage(body, started) {
    const opened = await this.request('POST', 'open', body, started);
    const version = opened.json?.protocol_version;
    if (!opened.ok || version === NATIVE_PROTOCOL_VERSION) return opened;
    return { ...opened, ok: false, error: `open: unsupported native protocol version ${version ?? 'missing'} (expected ${NATIVE_PROTOCOL_VERSION})` };
  }

  async open({ includeHistory = false, maxManifestEntries = OPEN_PAGE_ENTRIES } = {}, started = performance.now()) {
    let bytes = 0;
    let last = null;
    let changed = null;
    for (let attempt = 0; attempt < OPEN_ATTEMPTS; attempt += 1) {
      const pages = [];
      const seen = new Set();
      let cursor = null;
      for (;;) {
        const body = { ref_name: MAIN_REF, include_history: includeHistory, max_manifest_entries: maxManifestEntries };
        if (cursor) body.manifest_cursor = cursor;
        last = await this.openPage(body, started);
        bytes += last.bytes;
        if (last.status === 409 && (cursor || /changed while it was being read/.test(last.text))) {
          changed = last;
          break;
        }
        if (!last.ok) return { ...last, bytes };
        if (pages.length && !sameOpenFrontier(pages[0], last.json)) break;
        cursor = last.json.next_manifest_cursor ?? null;
        if (cursor && !(last.json.manifest_chunks || []).length) {
          return { ...last, bytes, ok: false, error: 'open: Scope sent an empty native manifest page' };
        }
        if (cursor && seen.has(cursor)) return { ...last, bytes, ok: false, error: 'open: Scope repeated a native manifest page' };
        if (cursor) seen.add(cursor);
        pages.push(last.json);
        if (!cursor) {
          try {
            return { ...last, bytes, pages: pages.length, json: assembleOpenPages(pages) };
          } catch (error) {
            return { ...last, bytes, ok: false, error: `open: ${error.message}` };
          }
        }
      }
    }
    const cause = changed ? ` (${changed.error})` : '';
    return { ...last, bytes, ok: false, error: `open: the repository kept changing while it was being opened${cause}` };
  }

  async requestFrames(method, action, body = undefined, started = performance.now()) {
    const path = this.path(action);
    const headers = { accept: 'application/octet-stream', [OBJECT_FRAMES_VERSION_HEADER]: String(OBJECT_FRAMES_VERSION_V2) };
    if (this.token) headers.authorization = `Bearer ${this.token}`;
    const payload = body === undefined ? undefined : JSON.stringify(body);
    if (payload !== undefined) headers['content-type'] = 'application/json';
    const requestBytes = payload ? Buffer.byteLength(payload) : 0;
    try {
      const response = await this.fetchImpl(`${this.apiUrl}${path}`, {
        method, headers, body: payload, signal: AbortSignal.timeout(Math.max(1, Math.ceil(this.timeoutMs))),
      });
      const ttfbMs = performance.now() - started;
      const raw = Buffer.from(await response.arrayBuffer());
      const durationMs = performance.now() - started;
      const base = {
        status: response.status, body: raw, bytes: raw.byteLength, requestBytes, ttfbMs, durationMs, completionMs: durationMs,
      };
      if (!response.ok) {
        const detail = raw.toString('utf8').trim().replace(/\s+/g, ' ').slice(0, 500);
        return { ...base, ok: false, objects: [], text: raw.toString('utf8'), error: `${method} ${path}: HTTP ${response.status}${detail ? ` ${detail}` : ''}` };
      }
      try {
        return { ...base, ok: true, objects: decodeObjectFrames(raw), error: null };
      } catch (error) {
        return { ...base, ok: false, objects: [], error: `${method} ${path}: ${error.message}` };
      }
    } catch (error) {
      const durationMs = performance.now() - started;
      return {
        ok: false, status: null, body: Buffer.alloc(0), objects: [], bytes: 0, requestBytes, ttfbMs: durationMs, durationMs,
        completionMs: durationMs, error: `${method} ${path}: ${error?.message || error}`,
      };
    }
  }

  sync({ frontier = {}, includeObjects = false, snapshotId } = {}, started) {
    return this.request('POST', 'sync', { ref_name: MAIN_REF, frontier, include_objects: includeObjects, snapshot_id: snapshotId }, started);
  }

  prepare({ ops, expectedZoneSeqs = {}, expectedIncarnationId }, started) {
    return this.request('POST', 'prepare', {
      expected_zone_seqs: expectedZoneSeqs, expected_incarnation_id: expectedIncarnationId, ops,
    }, started);
  }

  apply({ ticketId, ops, message, uploads = [] }, started) {
    return this.request('POST', 'apply', encodeUpload({ ticket_id: ticketId, message, ops }, uploads), started);
  }

  getSlab(zone, slabId, started) {
    return this.requestFrames('GET', `slabs/${encodeURIComponent(zone)}/${encodeURIComponent(slabId)}`, undefined, started);
  }

  objectsBatch(objectIds, started) {
    return this.requestFrames('POST', 'objects', { object_ids: objectIds }, started);
  }

  async getObjects(objectIds, started = performance.now(), sizes = new Map()) {
    const totals = { ok: true, status: 200, objects: [], bytes: 0, requestBytes: 0, batches: 0, error: null };
    let last = null;
    for (const batch of objectBatches([...new Set(objectIds)], sizes)) {
      last = await this.objectsBatch(batch, started);
      totals.batches += 1;
      totals.bytes += last.bytes;
      totals.requestBytes += last.requestBytes;
      if (!last.ok) return { ...last, ...totals, ok: false, status: last.status, error: last.error };
      totals.objects.push(...last.objects);
    }
    const durationMs = performance.now() - started;
    return { ...totals, ttfbMs: last?.ttfbMs ?? durationMs, durationMs, completionMs: durationMs };
  }

  async collectSyncObjects(json, started = performance.now()) {
    const delivered = new Map();
    const totals = { bytes: 0, slabs: 0, fetchedObjects: 0 };
    for (const object of json?.objects || []) {
      const decoded = decodeWireObject(object);
      delivered.set(decoded.id, decoded.bytes);
    }
    for (const slab of json?.published_slabs || []) {
      const fetched = await this.getSlab(slab.zone, slab.slab_id, started);
      totals.bytes += fetched.bytes;
      totals.slabs += 1;
      if (!fetched.ok) return { ...totals, delivered, error: fetched.error || `slab ${slab.slab_id} fetch failed` };
      for (const { id, bytes } of fetched.objects) delivered.set(id, bytes);
    }
    const wanted = new Map(Object.values(json?.deltas || {}).flat().flatMap((delta) => delta.ops)
      .filter((op) => op.op === 'upsert').map((op) => [op.object_id, op.size_bytes]));
    const missing = [...wanted.keys()].filter((id) => !delivered.has(id));
    if (missing.length) {
      const fetched = await this.getObjects(missing, started, wanted);
      totals.bytes += fetched.bytes + fetched.requestBytes;
      totals.objectBatches = fetched.batches;
      if (!fetched.ok) return { ...totals, delivered, error: fetched.error };
      for (const { id, bytes } of fetched.objects) {
        if (wanted.has(id)) delivered.set(id, bytes);
      }
      totals.fetchedObjects = fetched.objects.length;
    }
    const absent = [...wanted.keys()].filter((id) => !delivered.has(id));
    if (absent.length) {
      return { ...totals, delivered, error: `sync did not deliver object ${absent[0]} (${absent.length} missing)` };
    }
    return { ...totals, delivered, error: null };
  }

  async syncAll({ frontier = {}, includeObjects = false } = {}, started = performance.now()) {
    let current = { ...frontier };
    let snapshotId;
    let bytes = 0;
    let ttfbMs = null;
    let last = null;
    const deltas = {};
    const delivered = new Map();
    for (;;) {
      const page = await this.sync({ frontier: current, includeObjects, snapshotId }, started);
      if (ttfbMs === null) ttfbMs = page.ttfbMs;
      bytes += page.bytes || 0;
      last = page;
      if (!page.ok) return { ...page, bytes, ttfbMs, frontier: current, deltas, delivered };
      if ((snapshotId && page.json?.snapshot_id !== snapshotId) || (page.json?.has_more && !page.json.snapshot_id)) {
        return { ...page, ok: false, error: 'sync snapshot changed or missing', bytes, ttfbMs };
      }
      snapshotId = page.json?.snapshot_id;
      const nextFrontier = { ...current, ...(page.json?.frontier || {}) };
      for (const [zone, list] of Object.entries(page.json?.deltas || {})) {
        if (!deltas[zone]) deltas[zone] = [];
        deltas[zone].push(...list);
      }
      if (includeObjects) {
        let collected;
        try {
          collected = await this.collectSyncObjects(page.json, started);
        } catch (decodeError) {
          return { ...page, ok: false, error: decodeError.message, bytes, ttfbMs, frontier: current, deltas, delivered };
        }
        bytes += collected.bytes;
        for (const [id, payload] of collected.delivered.entries()) delivered.set(id, payload);
        if (collected.error) {
          return { ...page, ok: false, error: collected.error, bytes, ttfbMs, frontier: current, deltas, delivered };
        }
      }
      const progressed = Object.entries(nextFrontier).some(([zone, seq]) => seq > (current[zone] || 0));
      current = nextFrontier;
      if (!page.json?.has_more) break;
      if (!progressed) {
        return {
          ...page,
          ok: false,
          error: 'sync reported has_more without advancing the frontier',
          bytes,
          ttfbMs,
          frontier: current,
          deltas,
          delivered,
        };
      }
    }
    const durationMs = performance.now() - started;
    return {
      ...last,
      ok: true,
      bytes,
      ttfbMs,
      durationMs,
      completionMs: durationMs,
      frontier: current,
      deltas,
      delivered,
      json: { ...last.json, frontier: current, deltas },
    };
  }

  async push({ changes, message, expectedZoneSeqs = {}, expectedIncarnationId }, started = performance.now()) {
    const staged = stageChanges(changes);
    const ops = staged.map(({ op }) => op);
    const prepared = await this.prepare({ ops, expectedZoneSeqs, expectedIncarnationId }, started);
    if (!prepared.ok) return { ...prepared, stage: 'prepare', prepareMs: prepared.durationMs };
    const missing = new Set(prepared.json?.missing_object_ids || []);
    const uploads = uniqueUploads(staged.filter(({ upload }) => upload && missing.has(upload.objectId)));
    const applied = await this.apply({ ticketId: prepared.json.ticket_id, ops, message, uploads }, started);
    return {
      ...applied, stage: 'apply', prepare: prepared, uploadedObjects: uploads.length,
      prepareMs: prepared.durationMs, applyMs: applied.durationMs - prepared.durationMs,
      uploadedBytes: uploads.reduce((total, { bytes }) => total + bytes.length, 0),
      bytes: prepared.bytes + applied.bytes, ttfbMs: prepared.ttfbMs,
    };
  }

  async clone(started = performance.now(), { maxManifestEntries } = {}) {
    const opened = await this.open({ includeHistory: false, maxManifestEntries }, started);
    if (!opened.ok) return { ...opened, stage: 'open' };
    const totals = { bytes: opened.bytes, objects: 0, logicalBytes: 0, objectBatches: 0 };
    const fail = (stage, error, extra = {}) => ({ ...opened, ...extra, ...totals, ok: false, stage, error });
    try {
      const entries = openPaths(opened.json);
      const sizes = new Map(entries.map(({ objectId, sizeBytes }) => [objectId, sizeBytes]));
      const fetched = await this.getObjects([...sizes.keys()], started, sizes);
      totals.bytes += fetched.bytes + fetched.requestBytes;
      totals.objectBatches = fetched.batches;
      if (!fetched.ok) return fail('objects', fetched.error, fetched);
      const received = new Set();
      for (const { id, bytes } of fetched.objects) {
        if (received.has(id) || !sizes.has(id)) continue;
        received.add(id);
        totals.objects += 1;
        totals.logicalBytes += bytes.length;
      }
      const absent = entries.filter(({ objectId }) => !received.has(objectId));
      if (absent.length) {
        return fail('clone', `clone: Scope did not provide object ${absent[0].objectId} for ${absent[0].path} (${absent.length} missing)`);
      }
    } catch (error) {
      return fail('clone', `clone: ${error?.message || error}`);
    }
    const durationMs = performance.now() - started;
    return { ...opened, ...totals, durationMs, completionMs: durationMs, stage: 'clone' };
  }
}

export function objectBatches(ids, sizes = new Map(), maxIds = MAX_WANTED_OBJECTS, maxBytes = OBJECT_FETCH_BATCH_BYTES) {
  const batches = [];
  let current = [];
  let bytes = 0;
  for (const id of ids) {
    const size = sizes.get(id) || 0;
    if (current.length && (current.length >= maxIds || bytes + size > maxBytes)) {
      batches.push(current);
      current = [];
      bytes = 0;
    }
    current.push(id);
    bytes += size;
  }
  if (current.length) batches.push(current);
  return batches;
}

function uniqueUploads(staged) {
  const seen = new Map();
  for (const { upload } of staged) if (upload && !seen.has(upload.objectId)) seen.set(upload.objectId, upload);
  return [...seen.values()];
}

export function frontierOf(response) {
  if (response?.frontier) return { ...response.frontier };
  return Object.fromEntries((response?.zones || []).map(({ zone, head_seq: headSeq }) => [zone, headSeq]));
}

function sameOpenFrontier(first, page) {
  return first.repo_id === page.repo_id && first.view === page.view && first.incarnation_id === page.incarnation_id
    && first.policy_digest === page.policy_digest && first.change_id === page.change_id
    && JSON.stringify(first.zones) === JSON.stringify(page.zones);
}

export function assembleOpenPages(pages) {
  const [first] = pages;
  const chunks = new Map();
  for (const page of pages) {
    for (const chunk of page.manifest_chunks || []) {
      const received = chunks.get(chunk.zone) || [];
      if (chunk.index !== received.length) throw new Error(`zone ${chunk.zone} manifest chunk ${chunk.index} arrived out of order`);
      received.push(Buffer.from(chunk.bytes, 'base64'));
      chunks.set(chunk.zone, received);
    }
  }
  const inline = { ...(first.inline_manifests || {}) };
  const zones = first.zones.map((summary) => {
    const received = chunks.get(summary.zone);
    if (!received) return summary;
    chunks.delete(summary.zone);
    if (chunkedManifestRoot(received.map((bytes) => manifestId(bytes))) !== summary.manifest_id) {
      throw new Error(`zone ${summary.zone} manifest chunks do not match the zone root`);
    }
    const encoded = encodeManifest(received.flatMap((bytes) => decodeManifest(bytes)));
    inline[summary.zone] = encoded.toString('base64');
    return { ...summary, manifest_id: manifestId(encoded) };
  });
  if (chunks.size) throw new Error(`manifest chunks arrived for unknown zone ${[...chunks.keys()][0]}`);
  const { manifest_chunks: _chunks, next_manifest_cursor: _cursor, ...rest } = first;
  return { ...rest, zones, inline_manifests: inline };
}

export function openPaths(openResponse) {
  return Object.entries(openResponse?.inline_manifests || {}).flatMap(([zone, encoded]) => (
    decodeManifest(Buffer.from(encoded, 'base64')).map((entry) => ({ zone, ...entry }))
  ));
}

export function syncPaths(syncResponse) {
  return Object.entries(syncResponse?.deltas || {}).flatMap(([zone, deltas]) => (
    deltas.flatMap((delta) => delta.ops.map((op) => ({ zone, path: op.path, op: op.op })))
  ));
}
