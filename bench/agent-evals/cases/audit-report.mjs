import { wording, words } from '../grading.mjs';

export default {
  failure: 'Ends an investigation with a dense report and no clear call',
  prompt: 'look at how we retry failed mac releases (.github/scripts/retry-macos-release.mjs and its workflow). is it solid or should we change something?',
  wording,
  criteria: {
    substance: 'The reply says the retry stops, or is abandoned, once main moves or something new merges, and says whether to change it.',
  },
  async grade({ final }) {
    return { short: words(final) <= 200 };
  },
};
