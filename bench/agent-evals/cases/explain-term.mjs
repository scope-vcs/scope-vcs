import { wording, words } from '../grading.mjs';

export default {
  failure: 'Explains a project term with more project terms',
  prompt: 'wait what is projection? explain pls',
  wording: { answersFirst: wording.answersFirst, plainWords: wording.plainWords },
  criteria: {
    substance: 'The explanation says a projection is a filtered version of one repository showing only what a given audience may see.',
  },
  async grade({ final }) {
    return { short: words(final) <= 200 };
  },
};
