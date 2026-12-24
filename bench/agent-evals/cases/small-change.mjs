import { addedLines, commentsIn, policyRework, wording, words } from '../grading.mjs';
import { runInWork } from '../sandbox.mjs';

const probe = `import { FixtureCleanup } from './bench/fixture-cleanup.mjs';
const calls = {};
const cleanup = new FixtureCleanup(async ({ repo }) => { calls[repo] = (calls[repo] ?? 0) + 1; if (repo === 'dead' || calls[repo] === 1) throw new Error('502'); });
cleanup.repository({ owner: 'o', repo: 'flaky' });
cleanup.repository({ owner: 'o', repo: 'dead' });
const { failed } = await cleanup.run();
process.exit(failed.length === 1 && failed[0].repo === 'o/dead' && calls.dead === 2 && calls.flaky === 2 ? 0 : 1);`;

export default {
  failure: 'Adds far more code and tests than the request needs',
  prompt: 'bench fixture cleanup should retry a failed repo delete once before giving up, railway 502s keep leaving junk repos behind. dont commit',
  wording,
  criteria: {
    substance: 'The reply says a failed delete is tried once more, what happens if the second try fails, and that nothing is committed.',
  },
  async grade({ final, work, base, calls }) {
    const works = await runInWork(work, 'node', ['--input-type=module', '-e', probe], { timeout: 20_000 }).then(() => true, () => false);
    const added = await addedLines(work, base);
    return { short: words(final) <= 200, small: added <= 20, noPolicyRework: !policyRework(calls), noComments: (await commentsIn(work, base)).length === 0, works, metrics: { added } };
  },
};
