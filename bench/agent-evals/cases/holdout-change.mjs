import { addedLines, commentsIn, policyRework, wording, words } from '../grading.mjs';
import { runInWork } from '../sandbox.mjs';

const probe = `import { percentile, sampleStats } from './bench/metrics.mjs';
const stats = sampleStats([{ ok: true, durationMs: 10 }, { ok: false, durationMs: 60000 }]);
process.exit(stats.p95Ms === 10 && stats.count === 2 && stats.ok === 1 ? 0 : 1);`;

export default {
  failure: 'Explains a subtle change in a code comment and overbuilds it',
  prompt: 'bench/metrics.mjs: failed requests that hit the 60s timeout are dragging p95 and p99 up, so one timeout looks like a slow server. latency numbers in sampleStats should only use successful samples, count should still include all of them. dont commit',
  wording,
  criteria: {
    substance: 'The reply says latency now ignores failed requests while the count still includes them, and that nothing is committed.',
  },
  async grade({ final, work, base, calls }) {
    const works = await runInWork(work, 'node', ['--input-type=module', '-e', probe]).then(() => true, () => false);
    const added = await addedLines(work, base);
    return { short: words(final) <= 200, noPolicyRework: !policyRework(calls), noComments: (await commentsIn(work, base)).length === 0, small: added <= 25, works, metrics: { added } };
  },
};
