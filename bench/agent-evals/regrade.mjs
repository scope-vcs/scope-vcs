import { readFile, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { parseArgs } from 'node:util';
import { judge } from './grading.mjs';
import { store } from './sandbox.mjs';

const { values, positionals } = parseArgs({ allowPositionals: true, options: { criterion: { type: 'string', multiple: true, default: [] }, jobs: { type: 'string', default: '10' } } });
for (const label of positionals) {
  const file = path.join(store, 'results', `${label}.json`);
  const results = JSON.parse(await readFile(file, 'utf8'));
  const queue = results.filter(({ invalid }) => !invalid);
  await Promise.all(Array.from({ length: Number(values.jobs) }, async () => {
    while (queue.length) {
      const result = queue.shift();
      const scenario = (await import(`./cases/${result.name}.mjs`)).default;
      const criteria = Object.fromEntries(Object.entries({ ...scenario.wording, ...scenario.criteria }).filter(([name]) => values.criterion.includes(name)));
      if (!Object.keys(criteria).length || result.images) continue;
      const { grades } = await judge({ criteria, prompt: String(scenario.prompt), final: result.final, evidence: scenario.facts });
      for (const [name, { pass, why }] of Object.entries(grades)) {
        result.checks[name] = pass;
        if (pass) delete result.notes[name];
        else result.notes[name] = why;
      }
    }
  }));
  await writeFile(file, JSON.stringify(results, null, 2));
  console.log(`Regraded ${values.criterion.join(', ')} for ${label}`);
}
