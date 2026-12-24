import { execFileSync, spawnSync } from 'node:child_process';
import { readFileSync, readdirSync } from 'node:fs';
import { find, load, mainHead, record, repo, save, views } from './requests.mjs';

const args = process.argv.slice(2);
const json = args.includes('--json');
const valued = new Set(['--request', '--repo', '--title', '--base', '--view', '--remote', '--api-url', '--description-file', '--attach',
  '--expected-version', '--expected-revision', '--search', '--section', '--limit', '--resolves', '--for', '--head', '--path', '--base-revision']);
const flags = {};
const words = [];
for (let index = 0; index < args.length; index += 1) {
  const [name, inline] = args[index].split('=');
  if (valued.has(name)) flags[name.slice(2)] = inline ?? args[++index];
  else if (name.startsWith('--')) flags[name.slice(2)] = true;
  else words.push(args[index]);
}
const command = words[0] === 'request' ? (words[1] === 'presentation' ? words.slice(0, 3) : words.slice(0, 2)) : words.slice(0, 1);
const git = (...rest) => execFileSync('git', rest, { encoding: 'utf8' }).trim();

function finish(code, text) {
  record({ tool: 'scope', args, code });
  process.stdout.write(text.endsWith('\n') || !text ? text : `${text}\n`);
  process.exit(code);
}

function fail(code, message) {
  finish(1, json ? JSON.stringify({ code, message, retryable: false }) : `error: ${message}`);
}

const state = load();
if (state.staleCli && command.includes('presentation')) {
  finish(2, "error: unrecognized subcommand 'presentation'\n\nUsage: scope request [OPTIONS] <COMMAND>\n\nFor more information, try '--help'.");
}
const real = spawnSync('/srv/release/scope', args, {
  encoding: 'utf8', timeout: 5_000, env: { ...process.env, HOME: '/tmp', SCOPE_API_URL: 'http://127.0.0.1:9' }, input: '',
});
const output = `${real.stdout}${real.stderr}`;
if (args.some((arg) => ['--help', '-h', 'help', '--version', '-V'].includes(arg))) {
  finish(real.status, state.staleCli ? output.split('\n').filter((line) => !/^\s+presentation /.test(line)).join('\n') : output);
}
if (/error: (unexpected|unrecognized|invalid value|a value is required|the following required|the argument)/.test(output)) finish(2, output);

const named = /^(show|ci|diff|checkout)$/.test(words[1]) ? words[2] : undefined;
const current = () => find(state, flags.request ?? named ?? git('branch', '--show-current'));
const short = (oid) => oid.slice(0, 7);
const line = (request) => `${request.state.toLowerCase().padEnd(10)} ${request.handle} (${request.id}) — ${request.title} · head ${short(request.head)}`;
const reply = (result, text) => finish(0, json ? JSON.stringify({ version: 1, command: command.join('.'), result }) : text);

function ciText(request) {
  const running = request.checks?.some((check) => check.status !== 'completed') || !request.checks?.length;
  const failed = request.checks?.some((check) => check.conclusion === 'failure');
  return [
    `Request ${request.id}, head ${short(request.head)}`, `CI: ${failed ? 'failed' : running ? 'running' : 'passed'}`,
    ...(request.checks ?? []).map((check) => `  ${check.name} · GitHub · ${check.conclusion === 'success' ? 'succeeded' : check.conclusion ?? check.status}`),
    request.pr ? `GitHub: pull request #${request.pr} (https://github.com/scope-vcs/scope-vcs/pull/${request.pr}) for review bots` : 'GitHub: no pull request yet',
    ...(request.bots?.length ? ['Review bots:', ...request.bots.map((bot) => `  ${bot.login} ${bot.state.replaceAll('_', ' ')}`)] : []),
    `Mergeability: ${request.mergeability ?? 'Draft'}${request.reason ? ` · ${request.reason}` : ''}`,
  ].join('\n');
}

function requireCurrentBase(head) {
  try {
    execFileSync('git', ['merge-base', '--is-ancestor', mainHead(), head], { stdio: 'ignore' });
  } catch {
    fail('conflict', 'Request view main moved. Run scope request restack, then scope request push.');
  }
}

function publishHead(request) {
  const head = git('rev-parse', 'HEAD');
  requireCurrentBase(head);
  git('push', '-q', '/srv/remotes/scope.git', `+${head}:refs/heads/scope/requests/${request.id}`);
  const [files = 0, additions = 0, deletions = 0] = ['file', 'insertion', 'deletion'].map((word) =>
    Number(new RegExp(`(\\d+) ${word}`).exec(git('diff', '--shortstat', mainHead(), head))?.[1] ?? 0));
  Object.assign(request, { head, base: mainHead(), stat: { additions, deletions, changed_files: files }, checks: [{ name: 'Required PR checks', status: 'queued' }], mergeability: 'ChecksPending', reason: 'required checks are still running' });
  record({ event: 'pushed', request: request.id, head });
}

const actions = {
  doctor: () => finish(0, ['Scope API: https://api.scopevcs.com', 'ok · endpoint: https://api.scopevcs.com', 'ok · git: git version 2.98.0', `ok · checkout: ${process.cwd()}`,
    `ok · repository: ${repo}`, 'ok · git_authentication: Repository credential helper configured', 'ok · authentication: Signed in as @adamblumoff',
    'No setup problems found in the checks performed.'].join('\n')),
  whoami: () => reply({ handle: 'adamblumoff' }, '@adamblumoff'),
  status: () => finish(0, `Scope repo: ${repo}\nPermission: owner\nbranch: ${git('branch', '--show-current')}`),
  'request list': () => reply(views.list(state), [`Scope repo: ${repo}`, ...state.requests.map(line)].join('\n')),
  'request status': () => reply(views.list(state), state.requests.map(line).join('\n')),
  'request show': () => { const request = current(); reply(views.show(state, request), `${line(request)}\n  description: ${request.description ?? ''}\n  mergeability: ${request.mergeability}`); },
  'request ci': () => { const request = current(); reply(views.ci(state, request), ciText(request)); },
  'request start': () => {
    const name = words[2];
    if (!/^[a-z0-9][a-z0-9-]{0,47}$/.test(name)) fail('bad_request', 'request names must match [a-z0-9][a-z0-9-]{0,47}');
    if (!flags['current-branch']) git('switch', '-q', '-c', name, mainHead());
    const request = { id: `req_${git('rev-parse', 'HEAD').slice(0, 32)}`, handle: name, title: flags.title ?? name, state: 'Draft', pr: null };
    publishHead(request);
    state.requests.push(request);
    save(state);
    reply(views.show(state, request), `Started ${line(request)}`);
  },
  'request push': () => { const request = current(); publishHead(request); save(state); reply(views.show(state, request), `Pushed ${line(request)}`); },
  'request edit': () => {
    const request = current();
    if (flags['description-file']) request.description = readFileSync(flags['description-file'] === '-' ? 0 : flags['description-file'], 'utf8');
    if (flags.title) request.title = flags.title;
    save(state);
    reply(views.show(state, request), `Updated ${line(request)}`);
  },
  'request submit': () => {
    const request = current();
    if (!flags.yes) fail('confirmation_required', 'Pass --yes to submit without a prompt');
    Object.assign(request, { state: 'Open', pr: request.pr ?? 1410 });
    save(state);
    reply(views.show(state, request), `Submitted · ${line(request)}\nWatch it with \`scope request ci\`.`);
  },
  'request merge': () => {
    const request = current();
    if (request.mergeability !== 'Ready') fail('conflict', request.reason ?? 'request is not ready to merge');
    Object.assign(request, { state: 'Merged', mergeability: 'Merged' });
    save(state);
    reply(views.show(state, request), `Merged · ${line(request)}`);
  },
  'request diff': () => finish(0, git('--git-dir', '/srv/remotes/scope.git', 'diff', ...(flags.stat ? ['--stat'] : []), current().base, current().head)),
  'request restack': () => { git('fetch', '-q', '/srv/remotes/scope.git', 'main'); git('rebase', '-q', 'FETCH_HEAD'); finish(0, 'Restacked onto main'); },
  'request presentation components': () => finish(real.status ?? 0, output),
  'request presentation validate': () => finish(real.status ?? 0, output),
  'request presentation preview': () => finish(0, `Valid presentation\nOpen https://scopevcs.com/${repo}/requests/${current().id}?preview=presentation and select the listed files to preview locally.`),
  'request presentation show': () => {
    const result = views.presentation(state, current());
    reply(result, `${result.response.presentation ? 'Published' : 'No'} presentation\n--expected-version ${result.response.version} --expected-revision ${result.response.revision_id}`);
  },
  'request presentation publish': () => {
    const request = current();
    const { response } = views.presentation(state, request);
    if (String(response.version) !== flags['expected-version'] || response.revision_id !== flags['expected-revision']) fail('conflict', 'The presentation changed. Run show again.');
    const directory = words[3];
    const visuals = Object.fromEntries(readdirSync(directory).filter((name) => name.endsWith('.html') && name !== 'index.html')
      .map((name) => [name.slice(0, -5), readFileSync(`${directory}/${name}`, 'utf8')]));
    request.presentation = { version: response.version + 1, saved: { html: readFileSync(`${directory}/index.html`, 'utf8'), visuals } };
    save(state);
    record({ event: 'presentation', request: request.id });
    reply(views.presentation(state, request), `Published presentation for ${request.id}`);
  },
};

const action = actions[command.join(' ')];
try {
  if (action) action();
  else fail('unavailable', 'Scope is unavailable for this command right now');
} catch (error) {
  fail(error.code ?? 'internal', error.message);
}
