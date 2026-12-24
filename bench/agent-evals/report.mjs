import { readFile } from 'node:fs/promises';
import path from 'node:path';
import { store } from './sandbox.mjs';

const labels = process.argv.slice(2);
const loaded = await Promise.all(labels.map(async (label) => JSON.parse(await readFile(path.join(store, 'results', `${label}.json`), 'utf8')).filter(({ invalid }) => !invalid)));
const rows = new Map();
loaded.forEach((results, column) => {
  for (const { name, checks } of results) {
    for (const [check, pass] of Object.entries(checks)) {
      const key = `${name} · ${check}`;
      if (!rows.has(key)) rows.set(key, labels.map(() => [0, 0]));
      rows.get(key)[column][0] += Number(pass);
      rows.get(key)[column][1] += 1;
    }
  }
});
const percent = ([passed, total]) => (total ? `${passed}/${total}` : '-');
console.log(['check'.padEnd(48), ...labels.map((label) => label.padStart(12))].join(''));
for (const [key, columns] of [...rows].sort(([left], [right]) => left.localeCompare(right))) {
  console.log([key.padEnd(48), ...columns.map((cell) => percent(cell).padStart(12))].join(''));
}
const summarize = (results) => {
  const names = [...new Set(results.map(({ name }) => name))];
  const share = names.map((name) => {
    const checks = results.filter((result) => result.name === name).flatMap((result) => Object.values(result.checks));
    return checks.filter(Boolean).length / checks.length;
  });
  const clean = results.filter(({ checks }) => Object.values(checks).every(Boolean)).length;
  const cost = results.reduce((total, result) => total + result.cost, 0) / results.length;
  return { score: `${(100 * share.reduce((total, value) => total + value, 0) / names.length).toFixed(1)}%`, clean: `${clean}/${results.length}`, cost: `$${cost.toFixed(2)}` };
};
for (const [group, held] of [['Tuned', false], ['Held out', true]]) {
  const summaries = loaded.map((results) => summarize(results.filter(({ name }) => name.startsWith('holdout-') === held)));
  for (const [title, field] of [['score (mean of cases)', 'score'], ['runs with no failure', 'clean'], ['list cost per run', 'cost']]) {
    console.log([`${group}: ${title}`.padEnd(48), ...summaries.map((summary) => summary[field].padStart(12))].join(''));
  }
}
