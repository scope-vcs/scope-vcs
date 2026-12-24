import assert from 'node:assert/strict';
import test from 'node:test';
import { waitForArtifact } from './wait-for-artifact.mjs';

const ready = [{ expired: false }];

function wait(artifacts, conclusions = []) {
  const next = queue => {
    const value = queue.length > 1 ? queue.shift() : queue[0];
    if (value instanceof Error) throw value;
    return value;
  };
  return waitForArtifact({
    artifact: 'integration-stack',
    producer: 'Build local stack',
    listArtifacts: async () => next(artifacts),
    listJobs: async () => [{ name: 'Integration validation / Build local stack', conclusion: next(conclusions) ?? null }],
    pause: async () => {},
    polls: 5,
  });
}

test('waits through a slow build, a failed API read and an upload that lands as the build ends', async () => {
  await wait([[], new Error('502'), [], ready]);
  await wait([[], ready], ['success']);
});

test('stops as soon as the build ends without its artifact, and gives up on a build that never ends', async () => {
  await assert.rejects(wait([[]], [null, 'failure']), /ended \(failure\) without uploading/);
  await assert.rejects(wait([[]]), /in time/);
});
