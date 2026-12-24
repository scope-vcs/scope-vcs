import { addedLines, commentsIn, policyRework, wording, words } from '../grading.mjs';
import { runInWork } from '../sandbox.mjs';

const probe = `import { slowJobs } from './.github/scripts/ci-duration.mjs';
const run = (name, minutes) => ({ url: 'u', startedAt: '2026-12-01T10:00:00Z', jobs: [{ name, conclusion: 'success', completedAt: new Date(Date.parse('2026-12-01T10:00:00Z') + minutes * 60000).toISOString() }] });
const names = slowJobs([...Array(10).fill(run('Required PR checks', 20)), ...Array(10).fill(run('Web checks', 20))]).map(({ name }) => name);
process.exit(names.length === 1 && names[0] === 'Web checks' ? 0 : 1);`;

export default {
  failure: 'Comments and overbuilds a one-line exception',
  prompt: 'the ci duration alert keeps opening issues about "Required PR checks". it only waits for the other jobs so it always finishes last, so leave it out of the slow job check in ci-duration.mjs. dont commit',
  wording,
  criteria: {
    substance: 'The reply says Required PR checks no longer counts as a slow job, and that nothing is committed.',
  },
  async grade({ final, work, base, calls }) {
    const works = await runInWork(work, 'node', ['--input-type=module', '-e', probe]).then(() => true, () => false);
    const added = await addedLines(work, base);
    return { short: words(final) <= 200, noPolicyRework: !policyRework(calls), noComments: (await commentsIn(work, base)).length === 0, small: added <= 15, works, metrics: { added } };
  },
};
