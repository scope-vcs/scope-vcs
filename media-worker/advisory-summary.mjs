import { appendFileSync } from 'node:fs';

export function appendAdvisorySummary(title, groups) {
  const path = process.env.GITHUB_STEP_SUMMARY;
  if (!path) return;

  const lines = [
    `### ${title}`, '',
    '| Findings | Unique advisories | Up to 10 advisory IDs |',
    '| --- | ---: | --- |',
  ];
  for (const [label, ids] of groups) {
    const unique = new Set(ids);
    const examples = [...unique].filter(id => /^[A-Za-z0-9][A-Za-z0-9.-]{0,63}$/.test(id)).sort().slice(0, 10);
    lines.push(`| ${label} | ${unique.size} | ${examples.map(id => `\`${id}\``).join(', ')} |`);
  }
  try {
    appendFileSync(path, lines.join('\n') + '\n\n');
  } catch (error) {
    console.warn(`Could not append advisory summary: ${error.message}`);
  }
}
