import { createInterface } from 'node:readline';
import { pathToFileURL } from 'node:url';
import { isDeepStrictEqual } from 'node:util';

export async function auditReplicas(deployment, replicas, lines) {
  const missing = new Set(replicas);
  if (!deployment || !missing.size || missing.has('') || replicas.length !== missing.size) {
    throw new Error('Usage: node bench/native-replicas.mjs DEPLOYMENT_ID REPLICA_ID... < startup.ndjson');
  }
  let policy;
  for await (const line of lines) {
    if (!line.trim()) continue;
    const event = JSON.parse(line);
    if (event.message !== 'native VCS storage policy' || event.deployment !== deployment) continue;
    const { replica, archive, evict, rotate_inline, replace_slabs, delete_retired, keep_seqs, keep_seconds, writer, readers, cohort, prune } = event;
    if (!replicas.includes(replica)) throw new Error('Unexpected replica in deployment');
    if (prune !== false || !Number.isSafeInteger(keep_seqs) || keep_seqs < 1 || !Number.isSafeInteger(keep_seconds) || keep_seconds < 0 ||
        ![archive, evict, rotate_inline, replace_slabs, delete_retired].every(value => typeof value === 'boolean') ||
        (evict && !archive) || !Number.isSafeInteger(writer) || writer < 1 ||
        typeof readers !== 'string' || !readers.split(',').includes(String(writer)) ||
        !/^[0-9a-f]{64}$/.test(cohort)) {
      throw new Error(`Invalid or destructive storage policy on ${replica}`);
    }
    const actual = { archive, evict, rotate_inline, replace_slabs, delete_retired, keep_seqs, keep_seconds, writer, readers, cohort, prune };
    if (policy && !isDeepStrictEqual(policy, actual)) throw new Error(`Storage policy differs on ${replica}`);
    policy = actual;
    missing.delete(replica);
  }
  if (missing.size) throw new Error(`Missing storage policy for ${[...missing].join(', ')}`);
  return { deployment, replicas, policy };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [, , deployment, ...replicas] = process.argv;
  console.log(JSON.stringify(await auditReplicas(deployment, replicas, createInterface({ input: process.stdin }))));
}
