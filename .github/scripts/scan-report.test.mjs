import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { actionableFindings } from './scan-report.mjs';

const finding = (fields = {}) => ({
  VulnerabilityID: 'CVE-2026-0001', PkgName: 'libssl3', Severity: 'HIGH',
  InstalledVersion: '1', FixedVersion: '2', ...fields,
});
const report = (findings = []) => ({
  SchemaVersion: 2, Metadata: { OS: { Family: 'debian' } },
  Results: [{ Class: 'os-pkgs', Type: 'debian', Target: 'Debian', Vulnerabilities: findings }],
});

test('blocks fixed high and critical findings across OS and language packages', () => {
  const input = report([finding(), finding({ Severity: 'MEDIUM' })]);
  input.Results.push({ Class: 'lang-pkgs', Target: 'package-lock.json', Vulnerabilities: [finding({ Severity: 'CRITICAL', PkgName: 'npm-package' })] });
  assert.deepEqual(actionableFindings(input).map((item) => item.PkgName), ['libssl3', 'npm-package']);
});

test('allows a complete clean report and retains unfixed findings without blocking', () => {
  assert.deepEqual(actionableFindings(report()), []);
  assert.deepEqual(actionableFindings(report([finding({ FixedVersion: '' }), finding({ FixedVersion: undefined })])), []);
});

test('summarizes unique advisories by severity and fix status without changing the gate', (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'scope-scan-report-'));
  t.after(() => rmSync(dir, { recursive: true }));
  const path = join(dir, 'report.json');
  const summary = join(dir, 'summary.md');
  const run = (findings) => {
    writeFileSync(path, JSON.stringify(report(findings)));
    return spawnSync(process.execPath, [new URL('./scan-report.mjs', import.meta.url).pathname, path], {
      env: { ...process.env, GITHUB_STEP_SUMMARY: summary },
    }).status;
  };
  assert.equal(run([
    finding({ FixedVersion: ' ' }),
    finding({ FixedVersion: undefined, PkgName: 'openssl' }),
    finding({ Severity: 'CRITICAL', FixedVersion: '', VulnerabilityID: 'bad|id\n# injected' }),
    finding({ Severity: 'LOW', VulnerabilityID: 'CVE-2026-0002' }),
  ]), 0);
  const text = readFileSync(summary, 'utf8');
  assert.match(text, /HIGH without a listed fix.*1.*CVE-2026-0001/);
  assert.match(text, /CRITICAL without a listed fix.*1/);
  assert.doesNotMatch(text, /injected|CVE-2026-0002/);

  assert.equal(run([finding(), finding({ PkgName: 'openssl' })]), 1);
  assert.match(readFileSync(summary, 'utf8'), /HIGH with a listed fix.*1.*CVE-2026-0001/);
});

test('does not suppress fixable kernel-header findings', () => {
  assert.equal(actionableFindings(report([finding({ PkgName: 'linux-libc-dev' })])).length, 1);
});

test('rejects absent, unsupported and malformed scan output', () => {
  for (const input of [null, {}, { ...report(), SchemaVersion: 1 }, { ...report(), Results: [] },
    { ...report(), Metadata: { OS: { Family: 'unknown' } } },
    report([finding({ Severity: 'INVALID' })]), report([finding({ FixedVersion: false })]),
    report([{}]), report(false)]) {
    assert.throws(() => actionableFindings(input));
  }
});
