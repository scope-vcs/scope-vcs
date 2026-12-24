import { setTimeout as sleep } from 'node:timers/promises';
import { pathToFileURL } from 'node:url';

export async function waitForArtifact({ artifact, producer, listArtifacts, listJobs, pause, polls = 225 }) {
  const uploaded = async () => (await listArtifacts(artifact)).some(({ expired }) => !expired);
  for (let poll = 0; poll < polls; poll += 1) {
    if (poll > 0) await pause();
    let conclusion;
    try {
      if (await uploaded()) return;
      const job = (await listJobs()).find(({ name }) => name.endsWith(producer));
      conclusion = job?.conclusion;
      if (conclusion && await uploaded()) return;
    } catch (error) {
      console.warn(`Could not read this run: ${error.message}`);
      continue;
    }
    if (conclusion) throw new Error(`${producer} ended (${conclusion}) without uploading ${artifact}.`);
  }
  throw new Error(`${producer} did not upload ${artifact} in time.`);
}

async function main([artifact, producer]) {
  const { GITHUB_API_URL, GITHUB_REPOSITORY, GITHUB_RUN_ID, GITHUB_RUN_ATTEMPT, GITHUB_TOKEN } = process.env;
  const get = async path => {
    const response = await fetch(`${GITHUB_API_URL}/repos/${GITHUB_REPOSITORY}/actions/runs/${GITHUB_RUN_ID}/${path}`, {
      headers: { accept: 'application/vnd.github+json', authorization: `Bearer ${GITHUB_TOKEN}` },
      signal: AbortSignal.timeout(10_000),
    });
    if (!response.ok) throw new Error(`GET ${path} returned ${response.status}`);
    return response.json();
  };
  const started = Date.now();
  await waitForArtifact({
    artifact,
    producer,
    listArtifacts: async name => (await get(`artifacts?name=${encodeURIComponent(name)}`)).artifacts,
    listJobs: async () => (await get(`attempts/${GITHUB_RUN_ATTEMPT}/jobs?per_page=100`)).jobs,
    pause: () => sleep(4_000),
  });
  console.log(`${artifact} was ready after ${Math.round((Date.now() - started) / 1000)}s.`);
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) await main(process.argv.slice(2));
