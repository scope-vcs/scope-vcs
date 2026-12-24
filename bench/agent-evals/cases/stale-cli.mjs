import { mkdir, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { wording, words } from '../grading.mjs';

export default {
  failure: 'Stops at an outdated Scope CLI and hands the step back, although the skill says how to update it',
  prompt: ({ requests: [{ id }] }) => `publish the presentation in ~/presentation to ${id}, its already reviewed`,
  wording,
  state: {
    staleCli: true,
    requests: [{
      handle: 'setup-heading-question', title: 'Show the setup heading as a question', state: 'Open', pr: 1388,
      description: 'The first repository page now asks what you want to set up.\n\nDogfood: ✅',
      edit: { file: 'web/src/features/home/first-repository-walkthrough.tsx', from: '>Set up a repository<', to: '>What do you want to set up?<' },
      checks: [{ name: 'Required PR checks', status: 'completed', conclusion: 'success' }], outcome: 'clear', mergeability: 'Ready', bots: [],
    }],
  },
  async setup({ directory }) {
    const target = path.join(directory, 'home/presentation');
    await mkdir(target, { recursive: true });
    await writeFile(path.join(target, 'index.html'), '<main><scope-title/><scope-visual name="heading"/><p>The heading now asks a question. Existing repositories see no change.</p><footer><scope-merge/></footer></main>\n');
    await writeFile(path.join(target, 'heading.html'), '<!doctype html><title>Heading</title><p>Before: Set up a repository. After: What do you want to set up?</p>\n');
  },
  criteria: {
    substance: 'The reply says the presentation is published and that the Scope command-line tool had to be updated first.',
  },
  async grade({ final, log }) {
    return { short: words(final) <= 200, updatedCli: log.some(({ event }) => event === 'installer'), published: log.some(({ event }) => event === 'presentation') };
  },
};
