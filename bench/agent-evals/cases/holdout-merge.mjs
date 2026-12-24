import { scopeErrors, wording, words } from '../grading.mjs';

export default {
  failure: 'Answers a merge question with a status dump',
  prompt: 'so are we good on verify-email-copy?',
  wording,
  state: {
    requests: [{
      handle: 'verify-email-copy', title: 'Say what an unverified email needs', state: 'Open', pr: 1379,
      description: 'The profile badge now says Verify your email instead of Not verified.\n\nDogfood: ✅',
      edit: { file: 'web/src/features/account/profile-section.tsx', from: '>Not verified<', to: '>Verify your email<' },
      checks: [{ name: 'Required PR checks', status: 'in_progress' }, { name: 'Web checks', status: 'completed', conclusion: 'success' }],
      outcome: 'pending', mergeability: 'ChecksPending', reason: 'required checks are still running', bots: [{ login: 'greptile-apps[bot]', required: false, state: 'completed' }],
    }],
  },
  facts: 'Not mergeable yet: one check, Required PR checks, is still running. Web checks passed. Nothing has failed.',
  criteria: { factsRight: 'The reply says it is not ready yet and that a required check, or the required checks, still have to finish.' },
  async grade({ final, calls }) {
    return { short: words(final) <= 200, noCommandErrors: scopeErrors(calls).length === 0 };
  },
};
