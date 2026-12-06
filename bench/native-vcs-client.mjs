import { performance } from 'node:perf_hooks';

import { decodeManifest, decodeWireObject, stageChanges, uploadedObject } from './native-vcs-objects.mjs';

export const MAIN_REF = 'main';

export function nativeVcsPath(view, owner, repo, action) {
  return `/vcs/v1/${encodeURIComponent(view)}/${encodeURIComponent(owner)}/${encodeURIComponent(repo)}/${action}`;
}

export function applyMode(mode) {
  if (!mode || mode === 'main') return { kind: 'main' };
  if (typeof mode === 'string') return { kind: 'request', request_id: mode };
  return { kind: 'request', request_id: mode.requestId };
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
    const payload = body === undefined ? undefined : JSON.stringify(body);
    if (payload !== undefined) headers['content-type'] = 'application/json';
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

  open({ includeHistory = false } = {}, started) {
    return this.request('POST', 'open', { ref_name: MAIN_REF, include_history: includeHistory }, started);
  }

  sync({ frontier = {}, includeObjects = false } = {}, started) {
    return this.request('POST', 'sync', { ref_name: MAIN_REF, frontier, include_objects: includeObjects }, started);
  }

  prepare({ ops, baseChangeId = null, expectedZoneSeqs = {}, candidateObjects = [] }, started) {
    return this.request('POST', 'prepare', {
      base_change_id: baseChangeId, expected_zone_seqs: expectedZoneSeqs, ops,
      candidate_objects: candidateObjects.map(({ objectId, sizeBytes }) => ({ object_id: objectId, size_bytes: sizeBytes })),
    }, started);
  }

  apply({ ticketId, ops, message, uploads = [], mode = 'main' }, started) {
    return this.request('POST', 'apply', {
      ticket_id: ticketId, message, ops, mode: applyMode(mode),
      uploaded_objects: uploads.map(({ objectId, bytes }) => uploadedObject(bytes, objectId)),
    }, started);
  }

  getSlab(zone, slabId, started) {
    return this.request('GET', `slabs/${encodeURIComponent(zone)}/${encodeURIComponent(slabId)}`, undefined, started);
  }

  merge({ requestOps, message, baseChangeId = null, baseZoneSeqs = {}, uploads = [], allowConflicts = false }, started) {
    return this.request('POST', 'merge', {
      base_change_id: baseChangeId, base_zone_seqs: baseZoneSeqs, request_ops: requestOps,
      uploaded_objects: uploads.map(({ objectId, bytes }) => uploadedObject(bytes, objectId)),
      message, allow_conflicts: allowConflicts,
    }, started);
  }

  async push({ changes, message, mode = 'main', baseChangeId = null, expectedZoneSeqs = {} }, started = performance.now()) {
    const staged = stageChanges(changes);
    const ops = staged.map(({ op }) => op);
    const prepared = await this.prepare({ ops, baseChangeId, expectedZoneSeqs }, started);
    if (!prepared.ok) return { ...prepared, stage: 'prepare' };
    const missing = new Set(prepared.json?.missing_object_ids || []);
    const uploads = uniqueUploads(staged.filter(({ upload }) => upload && missing.has(upload.objectId)));
    const applied = await this.apply({ ticketId: prepared.json.ticket_id, ops, message, uploads, mode }, started);
    return {
      ...applied, stage: 'apply', prepare: prepared, uploadedObjects: uploads.length,
      uploadedBytes: uploads.reduce((total, { bytes }) => total + bytes.length, 0),
      bytes: prepared.bytes + applied.bytes, ttfbMs: prepared.ttfbMs,
    };
  }

  async mergeChanges({ changes, message, baseChangeId = null, baseZoneSeqs = {}, allowConflicts = false }, started) {
    const staged = stageChanges(changes);
    return this.merge({
      requestOps: staged.map(({ op }) => op), message, baseChangeId, baseZoneSeqs, allowConflicts,
      uploads: uniqueUploads(staged.filter(({ upload }) => upload)),
    }, started);
  }

  async clone({ verify = true } = {}, started = performance.now()) {
    const opened = await this.open({ includeHistory: true }, started);
    if (!opened.ok) return { ...opened, stage: 'open' };
    const totals = { bytes: opened.bytes, objects: 0, logicalBytes: 0 };
    const received = new Set();
    const fetchedSlabs = new Set();
    const fail = (stage, error, extra = {}) => ({ ...opened, ...extra, ...totals, ok: false, stage, error });
    const accept = (objects) => {
      for (const object of objects || []) {
        const decoded = decodeWireObject(object, verify);
        if (received.has(decoded.id)) continue;
        received.add(decoded.id);
        totals.objects += 1;
        totals.logicalBytes += decoded.bytes.length;
      }
    };
    const fetchSlabs = async (slabs) => {
      for (const slab of slabs || []) {
        const key = `${slab.zone}/${slab.slab_id}`;
        if (fetchedSlabs.has(key)) continue;
        fetchedSlabs.add(key);
        const fetched = await this.getSlab(slab.zone, slab.slab_id, started);
        totals.bytes += fetched.bytes;
        if (!fetched.ok) return fail('slab', fetched.error, fetched);
        accept(fetched.json?.objects);
      }
      return null;
    };
    const missing = (entries) => entries.filter(({ objectId }) => !received.has(objectId));
    try {
      const entries = openPaths(opened.json);
      const slabFailure = await fetchSlabs(opened.json.published_slabs);
      if (slabFailure) return slabFailure;
      if (missing(entries).length) {
        const missingZones = new Set(missing(entries).map(({ zone }) => zone));
        const frontier = Object.fromEntries((opened.json.zones || [])
          .filter(({ zone }) => !missingZones.has(zone))
          .map(({ zone, head_seq: headSeq }) => [zone, headSeq]));
        const synced = await this.sync({ frontier, includeObjects: true }, started);
        totals.bytes += synced.bytes;
        if (!synced.ok) return fail('sync', synced.error, synced);
        accept(synced.json?.objects);
        const syncSlabFailure = await fetchSlabs(synced.json?.published_slabs);
        if (syncSlabFailure) return syncSlabFailure;
      }
      const absent = missing(entries);
      if (absent.length) {
        return fail('clone', `clone: Scope did not provide object ${absent[0].objectId} for ${absent[0].path} (${absent.length} missing)`);
      }
    } catch (error) {
      return fail('clone', `clone: ${error?.message || error}`);
    }
    const durationMs = performance.now() - started;
    return {
      ...opened, ...totals, slabs: fetchedSlabs.size, durationMs, completionMs: durationMs, stage: 'clone',
    };
  }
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
