import { cp, mkdir, rm, writeFile } from 'node:fs/promises';
import { homedir } from 'node:os';
import path from 'node:path';
import { parseArgs } from 'node:util';
import { git, root, store } from './sandbox.mjs';

const { values } = parseArgs({ options: { name: { type: 'string', default: 'baseline' }, 'system-prompt': { type: 'string' }, from: { type: 'string' } } });
const target = path.join(store, 'variants', values.name);
await rm(target, { recursive: true, force: true });
if (values.from) {
  await cp(path.join(store, 'variants', values.from), target, { recursive: true });
} else {
  await mkdir(path.join(target, 'repo'), { recursive: true });
  await cp(path.join(homedir(), '.claude/CLAUDE.md'), path.join(target, 'CLAUDE.md'), { dereference: true });
  await cp(path.join(homedir(), '.agents/skills'), path.join(target, 'skills'), { recursive: true, dereference: true });
  if (values['system-prompt']) await cp(values['system-prompt'], path.join(target, 'system-prompt.md'));
  else await writeFile(path.join(target, 'system-prompt.md'), '');
  await writeFile(path.join(store, 'base'), await git(root, 'rev-parse', 'HEAD'));
}
console.log(target);
