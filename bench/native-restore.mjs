import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { pathToFileURL } from 'node:url';
import { isDeepStrictEqual } from 'node:util';

function requireMatch(condition, field) {
  if (!condition) throw new Error('Unverified native restore for ' + field);
}

export function verifiedRestore(source, restored, backup, now = Math.floor(Date.now() / 1000)) {
  const { writer_version, captured_at_unix, views } = backup;
  requireMatch(Number.isSafeInteger(writer_version) && writer_version > 0 && writer_version <= 32767, 'writer');
  requireMatch(Number.isSafeInteger(captured_at_unix) && captured_at_unix > 0 && captured_at_unix <= now, 'backup time');
  requireMatch(Array.isArray(views) && views.length && views.every(view => typeof view === 'string' && view.trim()) && new Set(views).size === views.length, 'views');
  const report = source.inventory;
  requireMatch([report.repo_id, report.incarnation_id].every(value => typeof value === 'string' && value.trim()), 'repository');
  for (const sample of [source, restored]) {
    const inventory = sample.inventory;
    for (const category of ['missing', 'unavailable', 'corrupt']) {
      requireMatch(inventory[category]?.count === 0, category);
    }
    requireMatch(inventory.pending_without_object === 0, 'pending objects');
    for (const field of ['repo_id', 'incarnation_id', 'zones', 'open_request_heads', 'request_pins',
      'invalidated_request_heads', 'inline_by_key', 'slabs_by_key', 'archives_by_key', 'retired_by_key', 'pending_by_key']) {
      requireMatch(inventory[field] != null && isDeepStrictEqual(inventory[field], report[field]), field);
    }
    requireMatch(isDeepStrictEqual(Object.keys(sample.views).sort(), [...views].sort()), 'view coverage');
    for (const view of views) {
      for (const field of ['checkout', 'history', 'request_diffs', 'merge_bases', 'git_export']) {
        const digest = sample.views[view][field];
        requireMatch(typeof digest === 'string' && /^[0-9a-f]{64}$/.test(digest) && digest === source.views[view][field], view + '/' + field);
      }
    }
  }
  const archived_through = {};
  for (const [zone, inventory] of Object.entries(report.zones)) {
    const through = inventory.coverage?.archived_through;
    requireMatch(Number.isSafeInteger(through) && through >= inventory.history_floor && through <= inventory.head, zone);
    archived_through[zone] = through;
  }
  const evidence = createHash('sha256').update(JSON.stringify([source, restored, backup])).digest('hex');
  return { repo_id: report.repo_id, incarnation_id: report.incarnation_id, writer_version,
    evidence, archived_through, captured_at_unix };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const paths = process.argv.slice(2);
  if (paths.length !== 3) throw new Error('Usage: node bench/native-restore.mjs SOURCE RESTORED BACKUP');
  const inputs = await Promise.all(paths.map(async path => JSON.parse(await readFile(path, 'utf8'))));
  console.log(JSON.stringify([verifiedRestore(...inputs)]));
}
