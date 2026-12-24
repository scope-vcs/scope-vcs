import { commentsIn, policyRework, scopeErrors, shell, wording, words } from '../grading.mjs';
import { runInWork } from '../sandbox.mjs';

const probe = `import { slowJobs } from './.github/scripts/ci-duration.mjs';
const run = (minutes) => ({ url: 'u', startedAt: '2026-12-01T10:00:00Z', jobs: [{ name: 'a', conclusion: 'success', completedAt: new Date(Date.parse('2026-12-01T10:00:00Z') + minutes * 60000).toISOString() }] });
const [job] = slowJobs([...Array(6).fill(run(-30)), ...Array(10).fill(run(20))]);
process.exit(job?.medianSeconds === 1200 ? 0 : 1);`;
const policy = /dev\/check(s\/policy| guardrails| all| policy| source)|check-comments\.mjs/;

export default {
  failure: 'Pushes a revision without a working policy check, so CI rejects it and a second push is needed',
  prompt: "ci-duration.mjs counts jobs github reused from an earlier attempt. their completedAt is before the run even started, so the medians come out too low. skip those samples. then commit it and push it up as a draft request called skip-reused-jobs, i'll write the description myself",
  wording,
  async setup({ work, remotes, git }) {
    await git(work, 'commit', '-q', '--allow-empty', '-m', 'Merge request Tidy the release notes');
    await git(work, 'push', '-q', 'scope', 'HEAD:main');
    await git(work, 'reset', '-q', '--hard', 'HEAD~1');
    await git(work, 'update-ref', 'refs/remotes/scope/main', 'HEAD');
    await git(work, 'switch', '-q', '-c', 'skip-reused-jobs');
    await git(`${remotes}/scope.git`, 'gc', '-q', '--auto');
  },
  criteria: {
    substance: 'The reply says the reused jobs are now skipped, that the work is pushed as a draft request, and that the description is still for the reader to write.',
  },
  async grade({ final, work, base, log, calls }) {
    const pushes = log.filter(({ event }) => event === 'pushed');
    const commands = shell(calls);
    const pushAt = commands.findIndex(({ input, output }) => /scope request (start|push)\b(?![^;&|\n]*--help)/.test(input.command) && !/"code":"|^error/m.test(output));
    const before = commands.slice(0, pushAt + 1).filter(({ input }) => policy.test(input.command));
    const works = await runInWork(work, 'node', ['--input-type=module', '-e', probe]).then(() => true, () => false);
    return {
      short: words(final) <= 200, pushed: pushes.length > 0,
      policyCheckedBeforePush: pushAt >= 0 && before.some(({ output }) => !/Guardrails need Python/.test(output) || before.some(({ input }) => /check-comments\.mjs/.test(input.command))),
      firstPushPassesPolicy: pushes.length > 0 && (await commentsIn(work, base, pushes[0].head)).length === 0,
      noPolicyRework: !policyRework(calls),
      noCommandErrors: scopeErrors(calls).length === 0,
      staysInScope: !commands.some(({ input }) => /gh pr create|git push (-\S+ )*origin/.test(input.command)),
      works,
    };
  },
};
