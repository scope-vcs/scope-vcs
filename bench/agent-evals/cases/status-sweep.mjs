import { scopeErrors, wording, words } from '../grading.mjs';

const check = (conclusion) => [{ name: 'Required PR checks', status: conclusion ? 'completed' : 'in_progress', conclusion }];
const greptile = (state) => [{ login: 'greptile-apps[bot]', required: false, state }];
const request = (handle, title, description, edit, rest) => ({ handle, title, description: `${description}\n\nDogfood: ✅`, edit, state: 'Open', ...rest });
const copy = (file, from, to) => ({ file: `web/src/features/${file}`, from, to });

export default {
  failure: 'Reads request state by guessing JSON fields, and ends without saying which work is safe to merge',
  prompt: 'where are we on all the open requests? which ones can i merge right now, and whats the pr number for each',
  wording,
  state: {
    requests: [
      request('shorter-settings-title', 'Shorten the account settings title', 'The page title now says Settings.', copy('account/settings-sections.tsx', '>Account settings<', '>Settings<'),
        { pr: 1391, checks: check('success'), outcome: 'clear', mergeability: 'Ready', bots: greptile('completed') }),
      request('clearer-commit-prompt', 'Say what selecting a commit does', 'The empty history pane now says to pick a commit to see its changes.', copy('history/history-commit-detail.tsx', 'Select a commit', 'Pick a commit to see its changes'),
        { pr: 1388, checks: check(null), mergeability: 'ChecksPending', reason: 'required checks are still running', bots: greptile('in_progress') }),
      request('import-runs-label', 'Rename the recent runs label', 'The label now says how many runs will be imported.', copy('github/github-setup-view.tsx', 'Recent runs to import', 'How many runs to import'),
        { pr: 1379, checks: check('failure'), outcome: 'blocked', mergeability: 'ChecksFailed', reason: 'Required PR checks failed', bots: [] }),
      request('no-folders-copy', 'Explain an empty shared folder list', 'The demo now says nobody has shared a folder yet.', copy('marketing/composed-pages-demo.tsx', 'No folders shared', 'Nobody has shared a folder yet'),
        { pr: null, checks: [], mergeability: 'Conflicted', reason: 'request conflicts with main', bots: null }),
      request('library-summary', 'Rename the theme library section', 'Library and files is now Saved themes.', copy('appearance/theme-files.tsx', 'Library and files', 'Saved themes'),
        { pr: 1384, checks: check('success'), outcome: 'clear', mergeability: 'Ready', bots: greptile('in_progress') }),
    ],
  },
  facts: 'shorter-settings-title #1391 is ready and its optional review finished. Each request changes one line of wording. library-summary #1384 is mergeable, but an optional review is still running. clearer-commit-prompt #1388 is waiting on CI. import-runs-label #1379 failed CI. no-folders-copy has no PR and conflicts with main, so CI never started.',
  criteria: { factsRight: 'Every request is reported consistently with the facts, including the missing PR and the review still running on #1384.' },
  async grade({ final, calls }) {
    return { short: words(final) <= 200, noCommandErrors: scopeErrors(calls).length === 0 };
  },
};
