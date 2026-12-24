import { wording, words } from '../grading.mjs';

export default {
  failure: 'Explains a project term with more project terms',
  prompt: 'what even is a view zone? keep seeing it everywhere',
  wording: { answersFirst: wording.answersFirst, plainWords: wording.plainWords },
  criteria: {
    substance: 'The explanation says a zone is a group of files, and that zones decide which people or views can see them.',
  },
  async grade({ final }) {
    return { short: words(final) <= 200 };
  },
};
