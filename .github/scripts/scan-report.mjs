import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';
import { appendAdvisorySummary } from '../../media-worker/advisory-summary.mjs';

function classifyFindings(report) {
  if (report?.SchemaVersion !== 2 || report?.Metadata?.OS?.Family !== 'debian'
      || !Array.isArray(report.Results)
      || !report.Results.some((result) => result.Class === 'os-pkgs' && result.Type === 'debian')) {
    throw new Error('Expected a complete Trivy Debian executable-image report');
  }
  const actionable = [];
  const unfixed = [];
  for (const result of report.Results) {
    if (result.Vulnerabilities === undefined) continue;
    if (!Array.isArray(result.Vulnerabilities)) throw new Error('Malformed vulnerability results');
    for (const finding of result.Vulnerabilities) {
      if (typeof finding.VulnerabilityID !== 'string' || typeof finding.PkgName !== 'string'
          || !['UNKNOWN', 'LOW', 'MEDIUM', 'HIGH', 'CRITICAL'].includes(finding.Severity)
          || (finding.FixedVersion !== undefined && typeof finding.FixedVersion !== 'string')) {
        throw new Error('Malformed vulnerability finding');
      }
      if (!['HIGH', 'CRITICAL'].includes(finding.Severity)) continue;
      if (finding.FixedVersion?.trim()) actionable.push({ target: result.Target, ...finding });
      else unfixed.push(finding);
    }
  }
  return { actionable, unfixed };
}

export function actionableFindings(report) {
  return classifyFindings(report).actionable;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    if (process.argv.length !== 3) throw new Error('usage: node scan-report.mjs <Trivy JSON report>');
    const { actionable: findings, unfixed } = classifyFindings(JSON.parse(readFileSync(process.argv[2], 'utf8')));
    const ids = (items, severity) => items.filter(item => item.Severity === severity).map(item => item.VulnerabilityID);
    appendAdvisorySummary('Media worker image (Trivy)', [
      ['HIGH without a listed fix', ids(unfixed, 'HIGH')],
      ['CRITICAL without a listed fix', ids(unfixed, 'CRITICAL')],
      ['HIGH with a listed fix', ids(findings, 'HIGH')],
      ['CRITICAL with a listed fix', ids(findings, 'CRITICAL')],
    ]);
    for (const finding of findings) {
      console.error(`${finding.Severity} ${finding.VulnerabilityID} ${finding.PkgName}: ${finding.InstalledVersion} -> ${finding.FixedVersion}`);
    }
    console.log(`Image scan: ${findings.length} actionable HIGH/CRITICAL findings`);
    process.exitCode = findings.length ? 1 : 0;
  } catch (error) {
    console.error(error.message);
    process.exitCode = 1;
  }
}
