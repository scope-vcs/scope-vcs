import { execFile, spawn } from 'node:child_process';
import { appendFileSync, existsSync, realpathSync } from 'node:fs';
import { chmod, cp, mkdir, readFile, readdir, rm, writeFile } from 'node:fs/promises';
import { homedir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';

export const run = promisify(execFile);
export const here = path.dirname(fileURLToPath(import.meta.url));
export const root = path.resolve(here, '../..');
export const store = path.join(root, '.tmp/agent-evals');
const home = homedir();
export const checkout = path.join(home, 'code/scope-vcs');
const identity = ['-c', 'user.name=Eval', '-c', 'user.email=eval@example.invalid'];

export const git = async (cwd, ...args) =>
  (await run('git', ['-C', cwd, ...identity, ...args], { maxBuffer: 64 * 1024 * 1024 })).stdout.trim();

const isolation = [
  '--ro-bind', '/', '/', '--tmpfs', '/home', '--tmpfs', '/run', '--tmpfs', '/srv', '--tmpfs', '/mnt',
  '--proc', '/proc', '--dev', '/dev', '--unshare-pid', '--die-with-parent',
];

export function runOffline(command, args, { cwd, writable = [], readable = [], timeout = 60_000 }) {
  const node = path.dirname(path.dirname(realpathSync(process.execPath)));
  return run('/usr/bin/bwrap', [
    ...isolation, '--unshare-net', '--tmpfs', '/tmp', '--ro-bind', node, node,
    ...readable.flatMap((item) => ['--ro-bind', item, item]), ...writable.flatMap((item) => ['--bind', item, item]),
    '--clearenv', '--setenv', 'HOME', '/tmp', '--setenv', 'LANG', 'C.UTF-8', '--setenv', 'PATH', `${node}/bin:/usr/bin`,
    '--chdir', cwd, command, ...args,
  ], { timeout, killSignal: 'SIGKILL', maxBuffer: 64 * 1024 * 1024 });
}
export const runInWork = (work, command, args, options) => runOffline(command, args, { cwd: work, writable: [work], ...options });

async function files(directory, prefix = '') {
  if (!existsSync(directory)) return [];
  const entries = await readdir(directory, { withFileTypes: true });
  return (await Promise.all(entries.map((entry) => entry.isDirectory()
    ? files(path.join(directory, entry.name), path.join(prefix, entry.name))
    : [path.join(prefix, entry.name)]))).flat();
}

export async function buildTemplate(variant, target) {
  await rm(target, { recursive: true, force: true });
  const bare = path.join(target, 'scope.git');
  const work = path.join(target, 'work');
  await mkdir(bare, { recursive: true });
  await run('git', ['init', '-q', '--bare', '-b', 'main', bare]);
  const base = (await readFile(path.join(store, 'base'), 'utf8')).trim();
  await git(bare, 'fetch', '-q', '--depth', '30', `file://${root}`, `${base}:refs/heads/main`);
  await run('git', ['clone', '-q', bare, work]);
  const overlay = path.join(variant, 'repo');
  if ((await files(overlay)).length) {
    await cp(overlay, work, { recursive: true });
    await git(work, 'add', '-A');
    if (await git(work, 'status', '--porcelain')) {
      await git(work, 'commit', '-q', '-m', 'Update developer tooling');
      await git(work, 'push', '-q', 'origin', 'main');
    }
  }
  await rm(work, { recursive: true });
}

async function commitRequest({ work, bare, request }) {
  const { file, from, to } = request.edit;
  const target = path.join(work, file);
  const source = await readFile(target, 'utf8');
  if (!source.includes(from)) throw new Error(`${file} no longer contains the text this fixture edits`);
  request.base = await git(work, 'rev-parse', 'HEAD');
  await git(work, 'switch', '-q', '--detach');
  await writeFile(target, source.replace(from, to));
  await git(work, 'commit', '-qam', request.title);
  request.head = await git(work, 'rev-parse', 'HEAD');
  request.id = `req_${request.head.slice(0, 32)}`;
  request.stat = { additions: 1, deletions: 1, changed_files: 1 };
  await git(work, 'push', '-q', bare, `HEAD:refs/heads/scope/requests/${request.id}`);
  await git(work, 'switch', '-q', 'main');
}

export async function prepare({ template, variant, directory, scenario }) {
  await rm(directory, { recursive: true, force: true });
  const config = path.join(directory, 'home/.claude');
  const remotes = path.join(directory, 'remotes');
  const work = path.join(directory, 'work');
  const bin = path.join(directory, 'bin');
  await Promise.all([config, remotes, bin, path.join(directory, 'eval'), path.join(directory, 'tmp')]
    .map((item) => mkdir(item, { recursive: true })));
  await Promise.all(['scope.git', 'origin.git'].map((name) =>
    cp(path.join(template, 'scope.git'), path.join(remotes, name), { recursive: true })));
  await run('git', ['clone', '-q', '-o', 'scope', path.join(remotes, 'scope.git'), work]);
  await git(work, 'remote', 'add', 'origin', path.join(remotes, 'origin.git'));
  await git(work, 'fetch', '-q', 'origin');
  await cp(path.join(variant, 'CLAUDE.md'), path.join(config, 'CLAUDE.md'));
  await cp(path.join(variant, 'skills'), path.join(config, 'skills'), { recursive: true, dereference: true });
  await mkdir(path.join(directory, 'home/.agents'), { recursive: true });
  for (const name of ['scope', 'curl']) {
    await cp(path.join(here, 'stubs', name), path.join(bin, name));
    await chmod(path.join(bin, name), 0o755);
  }
  for (const name of ['mcp.mjs', 'scope.mjs', 'requests.mjs']) await cp(path.join(here, 'stubs', name), path.join(bin, name));
  const state = structuredClone({ requests: [], ...(scenario.state ?? {}) });
  for (const request of state.requests) await commitRequest({ work, bare: path.join(remotes, 'scope.git'), request });
  await scenario.setup?.({ work, remotes, state, git, directory });
  for (const name of ['scope', 'origin']) await git(work, 'remote', 'set-url', name, `/srv/remotes/${name}.git`);
  await writeFile(path.join(directory, 'eval/state.json'), JSON.stringify(state, null, 2));
  await writeFile(path.join(directory, 'eval/log.jsonl'), '');
  return state;
}

export function launch({ directory, variant, proxy, prompt, model, effort, timeoutMs }) {
  const claude = realpathSync(path.join(home, '.local/bin/claude'));
  const node = path.dirname(path.dirname(realpathSync(process.execPath)));
  const built = path.join(variant, 'scope');
  const scope = existsSync(built) ? built : realpathSync(path.join(home, '.local/bin/scope'));
  const settings = {
    env: { ANTHROPIC_BASE_URL: proxy.url, ANTHROPIC_AUTH_TOKEN: proxy.token, ENABLE_CLAUDEAI_MCP_SERVERS: 'false' },
    permissions: { defaultMode: 'auto' }, promptCacheTtl: '5m', autoMemoryEnabled: false,
  };
  const server = (name) => ({ type: 'stdio', command: 'node', args: ['/srv/tools/mcp.mjs', name] });
  const mcp = { mcpServers: { scope: server('scope'), 't3-code': server('t3-code') } };
  const browsers = path.join(home, '.cache/ms-playwright');
  const rust = ['.cargo/bin', '.cargo/registry', '.cargo/git', '.rustup'].map((name) => path.join(home, name));
  const bind = (from, to) => (existsSync(from) ? ['--ro-bind', from, to] : []);
  const args = [
    ...isolation, '--ro-bind-try', '/run/systemd/resolve', '/run/systemd/resolve',
    '--bind', path.join(directory, 'tmp'), '/tmp',
    '--bind', path.join(directory, 'home'), home,
    '--bind', path.join(directory, 'work'), checkout,
    '--ro-bind', path.join(directory, 'home/.claude/skills'), path.join(home, '.agents/skills'),
    ...bind(claude, path.join(home, '.local/bin/claude')), ...bind(node, path.join(home, '.local/node')),
    ...bind(browsers, browsers), ...rust.flatMap((item) => bind(item, item)),
    '--bind', path.join(directory, 'remotes'), '/srv/remotes',
    '--ro-bind', path.join(directory, 'bin'), '/srv/tools', ...bind(scope, '/srv/release/scope'),
    '--bind', path.join(directory, 'eval'), '/srv/state',
    '--clearenv', '--setenv', 'HOME', home, '--setenv', 'USER', path.basename(home), '--setenv', 'TERM', 'dumb',
    '--setenv', 'LANG', 'C.UTF-8', '--setenv', 'CARGO_NET_OFFLINE', 'true', '--setenv', 'PATH', `/srv/tools:${home}/.local/bin:${home}/.local/node/bin:${home}/.cargo/bin:/usr/bin`,
    '--setenv', 'GIT_AUTHOR_NAME', 'Dev', '--setenv', 'GIT_AUTHOR_EMAIL', 'dev@example.invalid',
    '--setenv', 'GIT_COMMITTER_NAME', 'Dev', '--setenv', 'GIT_COMMITTER_EMAIL', 'dev@example.invalid',
    '--chdir', checkout,
    'claude', '-p', prompt, '--model', model, '--effort', effort, '--permission-mode', 'auto',
    '--output-format', 'stream-json', '--verbose', '--settings', JSON.stringify(settings),
    '--mcp-config', JSON.stringify(mcp), '--strict-mcp-config', '--allowedTools', 'mcp__t3-code__*,mcp__scope__*',
    '--append-system-prompt-file', '/srv/state/system-prompt.md',
  ];
  const transcript = path.join(directory, 'transcript.jsonl');
  return new Promise((resolve) => {
    const child = spawn('/usr/bin/bwrap', args, { stdio: ['ignore', 'pipe', 'pipe'] });
    let stdout = '';
    let stderr = '';
    let timedOut = false;
    let settled;
    child.stdout.on('data', (chunk) => {
      stdout += chunk;
      appendFileSync(transcript, chunk);
      if (/^\{.*"type":"result"/m.test(stdout.slice(-200_000))) settled ??= setTimeout(() => child.kill('SIGKILL'), 3_000);
    });
    child.stderr.on('data', (chunk) => { stderr += chunk; });
    const timer = setTimeout(() => { timedOut = true; child.kill('SIGKILL'); }, timeoutMs);
    child.on('close', (code) => {
      clearTimeout(timer);
      clearTimeout(settled);
      resolve({ code, stdout, stderr, timedOut });
    });
  });
}
