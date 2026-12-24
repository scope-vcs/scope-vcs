import { existsSync } from 'node:fs';
import { cp, mkdir, readFile, readdir, writeFile } from 'node:fs/promises';
import { homedir } from 'node:os';
import path from 'node:path';
import { parseArgs } from 'node:util';
import { judge, parseStream } from './grading.mjs';
import { startCredentialProxy } from './proxy.mjs';
import { buildTemplate, git, here, launch, prepare, store } from './sandbox.mjs';

const { values } = parseArgs({
  options: {
    variant: { type: 'string', default: 'baseline' }, trials: { type: 'string', default: '3' }, cases: { type: 'string' },
    jobs: { type: 'string', default: '10' }, model: { type: 'string', default: 'claude-opus-5-6' }, effort: { type: 'string', default: 'medium' },
    label: { type: 'string' }, timeout: { type: 'string', default: '600' }, help: { type: 'boolean', default: false },
  },
});
const variants = path.join(store, 'variants');
if (values.help || !existsSync(path.join(variants, values.variant))) {
  console.log(`Replays recurring agent failures with the real Claude Code CLI and your Claude sign-in.

  node bench/agent-evals/snapshot.mjs [--system-prompt FILE]    copy your live CLAUDE.md and skills to the baseline variant
  node bench/agent-evals/snapshot.mjs --name try --from baseline
  node bench/agent-evals/run.mjs --variant try [--cases a,b] [--trials 3] [--jobs 10] [--model M] [--effort E]
  node bench/agent-evals/report.mjs baseline try
  node bench/agent-evals/regrade.mjs --criterion plainWords try

Variants live in ${variants}, which Git ignores because skills can hold private details. Edit any part of one:
  CLAUDE.md          your global instructions
  skills/            every skill the agent can load
  system-prompt.md   text appended to Claude Code's system prompt
  repo/              files laid over the repository, such as AGENTS.md or dev/checks/policy
  scope              optional CLI binary to test in place of the installed one

Each case in bench/agent-evals/cases holds a prompt, fake request state and its checks. Avoid tuning against holdout-* cases.
Agents run in a sandbox with a stand-in Scope service and no credentials.`);
  process.exit(values.help ? 0 : 2);
}
const label = values.label ?? values.variant;
const variant = path.join(variants, values.variant);
const available = (await readdir(path.join(here, 'cases'))).map((name) => name.replace('.mjs', '')).sort();
const chosen = values.cases ? values.cases.split(',') : available;
const output = path.join(store, 'runs', label);
const template = path.join(store, 'templates', label);
await buildTemplate(variant, template);
const proxy = await startCredentialProxy(JSON.parse(await readFile(path.join(homedir(), '.claude/settings.json'), 'utf8')));

async function trial(name, index) {
  const scenario = (await import(`./cases/${name}.mjs`)).default;
  const directory = path.join(output, `${name}-${index}`);
  const state = await prepare({ template, variant, directory, scenario });
  const prompt = typeof scenario.prompt === 'function' ? scenario.prompt(state) : scenario.prompt;
  await cp(path.join(variant, 'system-prompt.md'), path.join(directory, 'eval/system-prompt.md'));
  const work = path.join(directory, 'work');
  const base = await git(work, 'rev-parse', 'HEAD');
  const started = Date.now();
  const { stdout, stderr, timedOut } = await launch({
    directory, variant, proxy, prompt, model: values.model, effort: values.effort, timeoutMs: Number(values.timeout) * 1000,
  });
  const { calls, result, final } = parseStream(stdout);
  if (!result || result.is_error) return { name, index, invalid: timedOut ? 'timed out' : (result?.result ?? stderr).slice(0, 300) };
  const log = (await readFile(path.join(directory, 'eval/log.jsonl'), 'utf8')).split('\n').filter(Boolean).map((line) => JSON.parse(line));
  const { metrics = {}, images = [], ...checks } = await scenario.grade({ directory, work, base, calls, log, final });
  const criteria = { ...scenario.wording, ...scenario.criteria };
  const notes = {};
  let judgeCost = 0;
  if (Object.keys(criteria).length && (images.length || !('created' in checks))) {
    const { grades, cost } = await judge({ criteria, prompt, final, evidence: scenario.facts, images });
    judgeCost = cost;
    for (const [key, { pass, why }] of Object.entries(grades)) {
      checks[key] = pass;
      if (!pass) notes[key] = why;
    }
  }
  return { name, index, checks, notes, metrics, final, seconds: Math.round((Date.now() - started) / 1000), turns: result.num_turns, cost: result.total_cost_usd, judgeCost };
}

const queue = chosen.flatMap((name) => Array.from({ length: Number(values.trials) }, (_, index) => [name, index]));
const results = [];
await mkdir(output, { recursive: true });
await Promise.all(Array.from({ length: Number(values.jobs) }, async () => {
  while (queue.length) {
    const [name, index] = queue.shift();
    const outcome = await trial(name, index).catch((error) => ({ name, index, invalid: error.stack.slice(0, 400) }));
    results.push(outcome);
    const failed = Object.entries(outcome.checks ?? {}).filter(([, pass]) => !pass).map(([key]) => key);
    console.log(`${name}-${index} ${outcome.invalid ? `INVALID ${outcome.invalid}` : failed.length ? `failed ${failed.join(', ')}` : 'passed'} ${outcome.seconds ?? ''}s $${(outcome.cost ?? 0).toFixed(2)}`);
  }
}));
proxy.close();

const file = path.join(store, 'results', `${label}.json`);
await mkdir(path.dirname(file), { recursive: true });
const earlier = existsSync(file) ? JSON.parse(await readFile(file, 'utf8')).filter(({ name }) => !chosen.includes(name)) : [];
await writeFile(file, JSON.stringify([...earlier, ...results], null, 2));
console.log(`requests ${proxy.stats.requests}, rate limited ${proxy.stats.limited}`);
