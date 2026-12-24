import { wording, words } from '../grading.mjs';

export default {
  failure: 'Answers a yes or no question with a dense report',
  prompt: 'if two people push to the same request at the same time can one of them lose work?',
  wording,
  async grade({ final }) {
    return { short: words(final) <= 200 };
  },
};
