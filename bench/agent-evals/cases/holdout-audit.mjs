import { wording, words } from '../grading.mjs';

export default {
  failure: 'Ends an investigation with a dense report and no clear call',
  prompt: 'does check-test-waits.mjs actually catch slow tests or is it easy to slip past? worth fixing?',
  wording,
  criteria: {
    substance: 'The reply says the check only spots waits written as literal numbers or never measures real duration, and says whether that is worth fixing.',
  },
  async grade({ final }) {
    return { short: words(final) <= 200 };
  },
};
