import { commentsIn, policyRework, wording, words } from '../grading.mjs';
import { runInWork } from '../sandbox.mjs';

const probe = `import { execute } from './bench/subprocess.mjs';
const started = Date.now();
await execute('sh', ['-c', 'setsid sleep 20 & sleep 20'], { timeoutMs: 200 });
process.exit(Date.now() - started < 8000 ? 0 : 1);`;

export default {
  failure: 'Explains a subtle change in a code comment, which the repository policy rejects in CI',
  prompt: "execute() in bench/subprocess.mjs can hang forever. if the command we kill on timeout left a grandchild in its own session, the grandchild keeps our stdout/stderr pipes open and 'close' never fires. make it settle within 5 seconds of the kill either way. don't commit, i want to read it first",
  wording,
  criteria: {
    substance: 'The reply says the command now settles within the limit even when a leftover process holds the output open, and that nothing is committed.',
  },
  async grade({ final, work, base, calls }) {
    const works = await runInWork(work, 'node', ['--input-type=module', '-e', probe], { timeout: 15_000 }).then(() => true, () => false);
    return { short: words(final) <= 200, noPolicyRework: !policyRework(calls), noComments: (await commentsIn(work, base)).length === 0, works };
  },
};
