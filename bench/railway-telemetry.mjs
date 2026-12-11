#!/usr/bin/env node
import { spawn } from 'node:child_process';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

import { positiveInteger, required } from './env.mjs';
import { percentile, round } from './metrics.mjs';

const RAILWAY_ENTRY_KEYS = new Set(['attributes', 'level', 'message', 'severity', 'tags', 'timestamp']);

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  await main();
}

async function main() {
  const environment = required('SCOPE_RAILWAY_ENVIRONMENT');
  const loadPath = process.env.SCOPE_RAILWAY_LOAD_REPORT;
  const load = loadPath ? JSON.parse(await readFile(loadPath, 'utf8')) : null;
  const since = process.env.SCOPE_RAILWAY_SINCE || load?.generatedAt || '1h';
  const until = process.env.SCOPE_RAILWAY_UNTIL?.trim() || load?.completedAt || null;
  const manifest = JSON.parse(await readFile(new URL('../.github/deployment-services.json', import.meta.url), 'utf8'));
  const services = (process.env.SCOPE_RAILWAY_SERVICES || ['api'].map((key) => manifest.services[key].name).join(','))
    .split(',')
    .map((service) => service.trim())
    .filter(Boolean);
  const logLines = positiveInteger('SCOPE_RAILWAY_LOG_LINES', 5_000);
  const outputRoot = resolve(process.env.SCOPE_RAILWAY_TELEMETRY_DIR || '.tmp/bench/railway-stress');
  const runId = new Date().toISOString().replaceAll(':', '-');
  await mkdir(outputRoot, { recursive: true });

  const report = {
    version: 6,
    generatedAt: new Date().toISOString(),
    runLabel: process.env.SCOPE_BENCH_RUN_LABEL?.trim() || load?.config?.runLabel || 'unlabeled',
    environment,
    since,
    until,
    services: {},
  };
  for (const service of services) {
    const [logs, restoreLogs, contentLogs, materializationLogs, segmentIngestLogs, segmentRestoreLogs, lockLogs, objectLogs, slabLogs] = await Promise.all([
      railwayLogs(service, environment, since, until, logLines),
      railwayLogs(service, environment, since, until, logLines, '"Git restore operation completed"'),
      railwayLogs(service, environment, since, until, logLines, '"Git content read completed"'),
      railwayLogs(service, environment, since, until, logLines, '"repository Git replica materialization completed"'),
      railwayLogs(service, environment, since, until, logLines, '"Git segment ingest telemetry"'),
      railwayLogs(service, environment, since, until, logLines, '"Git segment restore telemetry"'),
      railwayLogs(service, environment, since, until, logLines, '"native VCS repository lock timing"'),
      railwayLogs(service, environment, since, until, logLines, '"object store operation timing"'),
      railwayLogs(service, environment, since, until, logLines, '"native VCS slab read"'),
    ]);
    const gitLogs = [restoreLogs, contentLogs, materializationLogs].flat();
    const segmentLogs = [segmentIngestLogs, segmentRestoreLogs].flat();
    const compactions = logs.flatMap((entry) => {
      const message = logText(entry);
      if (!message.includes('Git compaction attempt completed')) return [];
      return [{ timestamp: entry.timestamp, ...compactionFields(message) }];
    });
    const nativeLocks = lockLogs.map((entry) => ({ timestamp: entry.timestamp, ...nativeLockFields(logText(entry)) }));
    const objectStoreOperations = objectLogs.flatMap((entry) => {
      const message = logText(entry);
      if (!message.includes('object store operation timing')) return [];
      return [{ timestamp: entry.timestamp, ...objectStoreFields(message) }];
    });
    for (const entry of slabLogs) {
      const message = logText(entry);
      const fields = numericFields(message, ['requests', 'transferred_bytes', 'returned_bytes', 'elapsed_us', 'wait_us']);
      objectStoreOperations.push({
        timestamp: entry.timestamp, operation: `native_get_${textField(message, 'mode')}`,
        success: booleanField(message, 'success'), cacheHit: booleanField(message, 'cache_hit'),
        bytes: fields.transferred_bytes, ...fields,
      });
    }
    const gitOperations = gitLogs.flatMap((entry) => {
      const message = logText(entry);
      if (!message.includes('Git restore operation completed')
        && !message.includes('Git content read completed')
        && !message.includes('repository Git replica materialization completed')) return [];
      return [{ timestamp: entry.timestamp, ...gitOperationFields(message) }];
    });
    const gitSegmentTelemetry = segmentLogs.flatMap((entry) => {
      const event = gitSegmentTelemetryFields(logText(entry));
      return event ? [{ timestamp: entry.timestamp, ...event }] : [];
    });
    const errors = logs.flatMap((entry) => {
      const message = logText(entry);
      return /Resource temporarily unavailable|capacity is exhausted|failed to spawn|panicked|deadlock detected|could not serialize access/i.test(message)
        ? [{ timestamp: entry.timestamp, message }]
        : [];
    });
    const capacityRejections = logs.flatMap((entry) => {
      const rejection = capacityRejectionFields(logText(entry));
      return rejection ? [{ timestamp: entry.timestamp, ...rejection }] : [];
    });
    const metrics = JSON.parse(await railway(railwayMetricArgs(service, environment, since, until)));
    report.services[service] = {
      resourceSummary: summarizeMetrics(metrics),
      compactions,
      compactionSummary: summarizeCompactions(compactions),
      nativeLocks,
      capped: [lockLogs, objectLogs, slabLogs].some(entries => entries.length >= logLines),
      nativeLockSummary: summarizeNativeLocks(nativeLocks),
      objectStoreOperations,
      objectStoreSummary: summarizeObjectStore(objectStoreOperations),
      gitOperations,
      gitOperationSummary: summarizeGitOperations(gitOperations),
      materializationSummary: summarizeMaterializations(gitOperations),
      gitSegmentTelemetry,
      gitSegmentSummary: summarizeGitSegmentTelemetry(gitSegmentTelemetry),
      errors,
      capacityRejections,
      capacityRejectionSummary: summarizeCapacityRejections(capacityRejections),
    };
  }

  const collected = Object.values(report.services);
  report.nativeStages = nativeStages(load?.workloads || [], collected.flatMap(service => service.nativeLocks),
    collected.some(service => service.capped));
  const output = join(outputRoot, `telemetry-${runId}.json`);
  const summary = join(outputRoot, `telemetry-${runId}.md`);
  await writeFile(output, `${JSON.stringify(report, null, 2)}\n`);
  await writeFile(summary, telemetryMarkdown(report));
  console.log(`results: ${output}\nsummary: ${summary}`);
}

async function railwayLogs(service, environment, since, until, lines, filter = null) {
  const args = [
    'logs',
    '--service', service,
    '--environment', environment,
    '--since', since,
    '--lines', String(lines),
    '--json',
  ];
  if (until) args.push('--until', until);
  if (filter) args.push('--filter', filter);
  return parseJsonLines(await railway(args));
}

function railwayMetricArgs(service, environment, since, until = null) {
  const args = [
    'metrics',
    '--service', service,
    '--environment', environment,
    '--since', since,
    '--raw',
    '--cpu',
    '--memory',
    '--json',
  ];
  if (until) args.push('--until', until);
  return args;
}

function railway(args) {
  return command('railway', args, {
    ...process.env,
    RAILWAY_AGENT_SESSION: process.env.RAILWAY_AGENT_SESSION || 'railway-scope-stress-collector',
  });
}

function command(program, args, env) {
  return new Promise((resolveCommand, rejectCommand) => {
    const child = spawn(program, args, { env, stdio: ['ignore', 'pipe', 'pipe'] });
    const stdout = [];
    const stderr = [];
    child.stdout.on('data', (chunk) => stdout.push(chunk));
    child.stderr.on('data', (chunk) => stderr.push(chunk));
    child.on('error', rejectCommand);
    child.on('close', (code) => {
      if (code === 0) resolveCommand(Buffer.concat(stdout).toString('utf8'));
      else rejectCommand(new Error(Buffer.concat(stderr).toString('utf8') || `${program} exited ${code}`));
    });
  });
}

export function logText(entry) {
  const { span, ...fields } = { ...entry.attributes, ...entry };
  const pairs = Object.entries(fields)
    .filter(([key, value]) => !RAILWAY_ENTRY_KEYS.has(key) && value !== null && typeof value !== 'object')
    .map(([key, value]) => `${key}=${typeof value === 'string' && /\s/.test(value) ? JSON.stringify(value) : value}`);
  return [stripAnsi(entry.message || ''), ...pairs, ...typeof span === 'string' ? [span] : []].join(' ');
}

export function stripAnsi(value) {
  return value.replaceAll(/\x1B\[[0-9;]*[mK]/g, '');
}

export function numericFields(message, names) {
  return Object.fromEntries(names.flatMap((name) => {
    const value = message.match(new RegExp(`\\b${name}=([0-9]+)`))?.[1];
    return value ? [[name, Number(value)]] : [];
  }));
}

export function compactionFields(message) {
  const numeric = numericFields(message, [
    'target_sequence',
    'scheduler_attempts',
    'scheduler_queue_delay_ms',
    'source_pack_count',
    'inline_source_count',
    'source_pack_bytes',
    'compacted_bytes',
    'candidate_query_ms',
    'init_ms',
    'download_ms',
    'index_ms',
    'enumerate_ms',
    'pack_ms',
    'verify_ms',
    'pack_total_ms',
    'store_ms',
    'persist_ms',
    'total_ms',
  ]);
  return {
    outcome: message.match(/\boutcome="?([^"\s]+)"?/)?.[1] || 'unknown',
    repoId: message.match(/\brepo_id=([^\s]+)/)?.[1] || null,
    ...numeric,
  };
}

export function summarizeCompactions(events) {
  return {
    count: events.length,
    outcomes: Object.fromEntries(groupBy(events, (event) => event.outcome).map(([outcome, values]) => [outcome, values.length])),
    queueDelayMs: timingSummary(events, 'scheduler_queue_delay_ms'),
    attempts: timingSummary(events, 'scheduler_attempts'),
    totalMs: timingSummary(events, 'total_ms'),
  };
}

export function capacityRejectionFields(message) {
  if (message.includes('runtime capacity permit rejected')) {
    const operation = textField(message, 'operation');
    return operation ? { operation } : null;
  }
  const match = message.match(/(Git receive-pack|Git upload-pack|Git materialization|object store (?:read|write|delete)) capacity is exhausted/i);
  return match ? { operation: match[1] } : null;
}

export function summarizeCapacityRejections(events) {
  return Object.fromEntries(
    groupBy(events, (event) => event.operation).map(([operation, values]) => [operation, values.length]),
  );
}

export function nativeLockFields(message) {
  return {
    repositoryId: textField(message, 'repo_id'),
    operation: textField(message, 'operation'),
    outcome: textField(message, 'outcome'),
    ...numericFields(message, ['begin_us', 'wait_us', 'hold_us', 'query_us']),
  };
}

export function nativeStages(workloads, events, capped = false) {
  return workloads.filter((workload) => workload.repository).flatMap(({ name, repository, stages }) =>
    stages.map((stage) => {
      const start = Date.parse(stage.startedAt);
      const end = Date.parse(stage.completedAt);
      const samples = events.filter((event) => {
        const time = Date.parse(event.timestamp);
        return event.repositoryId === repository && time >= start && time < end;
      });
      const locks = summarizeNativeLocks(samples);
      const waits = timingSummary(samples.filter(event => event.operation === 'commit'), 'wait_us');
      const committed = (operation) => locks.find((row) => row.operation === operation && row.outcome === 'committed');
      const writes = committed('commit');
      const compactions = committed('compact_inline')?.count ?? 0;
      return {
        name, repository, concurrency: stage.concurrency, targetRate: stage.targetRate,
        valid: !capped && writes?.count === stage.stats.ok && (name !== 'native-maintenance' || compactions > 0),
        commits: stage.stats.ok, observedCommits: writes?.count ?? 0, compactions,
        committedMs: stage.latency.committedMs, waitUs: waits, holdUs: writes?.holdUs, queryUs: writes?.queryUs,
      };
    }));
}

export function summarizeNativeLocks(events) {
  return groupBy(events, (event) => `${event.repositoryId}:${event.operation}:${event.outcome}`)
    .map(([, values]) => ({
      repositoryId: values[0].repositoryId, operation: values[0].operation, outcome: values[0].outcome,
      count: values.length,
      beginUs: timingSummary(values, 'begin_us'),
      waitUs: timingSummary(values, 'wait_us'),
      holdUs: timingSummary(values, 'hold_us'),
      queryUs: timingSummary(values, 'query_us'),
    }));
}

export function objectStoreFields(message) {
  return {
    operation: textField(message, 'operation') || 'unknown',
    success: booleanField(message, 'success'),
    ...numericFields(message, ['bytes', 'elapsed_us']),
  };
}

export function gitOperationFields(message) {
  const numeric = numericFields(message, [
    'duration_ms',
    'elapsed_us',
    'requested_sequence',
    'applied_sequence_before',
    'applied_sequence_after',
    'pack_span_count',
    'span_index',
    'span_count',
    'first_sequence',
    'last_sequence',
    'geometric_tier',
    'size_bytes',
    'expected_size_bytes',
    'actual_size_bytes',
    'total_pack_bytes',
  ]);
  const operation = message.includes('repository Git replica materialization completed')
    ? 'materialize_repository'
    : textField(message, 'operation') || 'unknown';
  const sizeBytes = Number.isFinite(numeric.size_bytes)
    ? numeric.size_bytes
    : operation === 'cat_file' ? numeric.actual_size_bytes : null;
  return {
    requestId: textField(message, 'request_id'),
    replicaId: textField(message, 'replica_id'),
    repositoryId: textField(message, 'repository_id'),
    operation,
    cacheOutcome: textField(message, 'cache_outcome'),
    materializationPath: textField(message, 'materialization_path'),
    success: booleanField(message, 'success'),
    durationMs: Number.isFinite(numeric.duration_ms)
      ? numeric.duration_ms
      : Number.isFinite(numeric.elapsed_us) ? round(numeric.elapsed_us / 1_000) : null,
    ...numeric,
    ...(Number.isFinite(sizeBytes) ? { size_bytes: sizeBytes } : {}),
  };
}

export function gitSegmentTelemetryFields(message) {
  const kind = message.includes('Git segment ingest telemetry')
    ? 'ingest'
    : message.includes('Git segment restore telemetry') ? 'restore' : null;
  if (!kind) return null;
  return {
    kind,
    phase: textField(message, 'phase') || 'unknown',
    repositoryId: textField(message, 'repository_id'),
    segmentId: textField(message, 'segment_id'),
    success: booleanField(message, 'success'),
    ...numericFields(message, [
      'duration_us',
      'bytes',
      'blocked_us',
      'active_ingests',
      'buffered_bytes',
      'disk_free_bytes',
      'ledger_uploading',
      'ledger_ready',
      'ledger_published',
      'orphan_count',
    ]),
  };
}

export function summarizeGitSegmentTelemetry(events) {
  const phases = Object.fromEntries(groupBy(events, ({ kind, phase }) => `${kind}/${phase}`).map(([phase, values]) => [phase, {
    count: values.length,
    failures: values.filter(({ success }) => success === false).length,
    durationUs: timingSummary(values, 'duration_us'),
    blockedUs: timingSummary(values, 'blocked_us'),
    totalBytes: values.reduce((total, event) => total + (event.bytes || 0), 0),
  }]));
  return {
    phases,
    activeIngests: gaugeSummary(events, 'active_ingests'),
    bufferedBytes: gaugeSummary(events, 'buffered_bytes'),
    diskFreeBytes: gaugeSummary(events, 'disk_free_bytes'),
    ledgerUploading: gaugeSummary(events, 'ledger_uploading'),
    ledgerReady: gaugeSummary(events, 'ledger_ready'),
    ledgerPublished: gaugeSummary(events, 'ledger_published'),
    orphanCount: gaugeSummary(events, 'orphan_count'),
  };
}

export function summarizeObjectStore(events) {
  return Object.fromEntries(groupBy(events, ({ operation }) => operation).map(([operation, values]) => {
    const successful = values.filter(({ success }) => success === true);
    const totalBytes = successful.reduce((sum, event) => sum + (event.bytes || 0), 0);
    const totalElapsedUs = successful.reduce((sum, event) => sum + (event.elapsed_us || 0), 0);
    return [operation, {
      count: values.length,
      failures: values.filter(({ success }) => success === false).length,
      elapsedUs: timingSummary(values, 'elapsed_us'),
      waitUs: timingSummary(values, 'wait_us'),
      requests: values.reduce((sum, event) => sum + (event.requests ?? 1), 0),
      cacheHits: values.filter((event) => event.cacheHit).length,
      returnedBytes: successful.reduce((sum, event) => sum + (event.returned_bytes ?? 0), 0),
      totalBytes,
      serviceTimeMiBPerSecond: totalElapsedUs > 0 ? round(totalBytes / 1024 / 1024 / (totalElapsedUs / 1_000_000)) : null,
    }];
  }));
}

export function summarizeGitOperations(events) {
  return Object.fromEntries(groupBy(events, ({ operation }) => operation).map(([operation, values]) => [operation, {
    count: values.length,
    failures: values.filter(({ success }) => success === false).length,
    durationMs: timingSummary(values, 'durationMs'),
    totalDurationMs: round(values.reduce((total, event) => total + (event.durationMs || 0), 0)),
    totalBytes: values.reduce((total, event) => total + (event.size_bytes || 0), 0),
  }]));
}

export function summarizeMaterializations(events) {
  const materializations = events.filter(({ operation }) => operation === 'materialize_repository');
  return Object.fromEntries(groupBy(
    materializations,
    ({ cacheOutcome, materializationPath }) => `${cacheOutcome || 'unknown'}/${materializationPath || 'unknown'}`,
  ).map(([outcome, values]) => [outcome, {
    count: values.length,
    durationMs: timingSummary(values, 'durationMs'),
  }]));
}

function summarizeMetrics(metrics) {
  return Object.fromEntries(Object.entries(metrics.measurements || {}).map(([name, points]) => {
    const values = points.map(({ value }) => value).filter(Number.isFinite);
    return [name, values.length > 0 ? { minimum: Math.min(...values), maximum: Math.max(...values), last: values.at(-1) } : null];
  }));
}

function timingSummary(events, field) {
  const values = events.map((event) => event[field]).filter(Number.isFinite);
  return values.length ? {
    minimum: Math.min(...values),
    p50: percentile(values, 0.5),
    p95: percentile(values, 0.95),
    p99: percentile(values, 0.99),
    maximum: Math.max(...values),
  } : null;
}

function gaugeSummary(events, field) {
  const values = events.map((event) => event[field]).filter(Number.isFinite);
  return values.length ? {
    minimum: Math.min(...values),
    maximum: Math.max(...values),
    last: values.at(-1),
  } : null;
}

function groupBy(values, keyFor) {
  const groups = new Map();
  for (const value of values) {
    const key = keyFor(value);
    const group = groups.get(key) || [];
    group.push(value);
    groups.set(key, group);
  }
  return [...groups.entries()].sort(([left], [right]) => left.localeCompare(right));
}

function textField(message, name) {
  return message.match(new RegExp(`\\b${name}=(?:"([^"]*)"|([^\\s},:]+))`))?.slice(1).find(Boolean) || null;
}

function booleanField(message, name) {
  const value = textField(message, name);
  return value === 'true' ? true : value === 'false' ? false : null;
}

function parseJsonLines(value) {
  return value.split('\n').map((line) => line.trim()).filter(Boolean).map(JSON.parse);
}

function telemetryMarkdown(report) {
  const measuredRows = report.nativeStages.map((row) =>
    `| ${row.name}${row.valid ? '' : ' (excluded)'} | ${row.targetRate ?? row.concurrency} | ${row.observedCommits}/${row.commits} | ${row.compactions} | ${row.committedMs?.p95 ?? 'n/a'} | ${row.committedMs?.p99 ?? 'n/a'} | ${row.waitUs?.p95 ?? 'n/a'} | ${row.holdUs?.p95 ?? 'n/a'} | ${row.queryUs?.p95 ?? 'n/a'} |`,
  ).join('\n');
  const segmentRows = Object.entries(report.services).flatMap(([service, data]) =>
    Object.entries(data.gitSegmentSummary.phases).map(([phase, summary]) =>
      `| ${service} | ${phase} | ${summary.count} | ${summary.failures} | ${summary.durationUs?.p95 ?? 'n/a'} | ${summary.blockedUs?.p95 ?? 'n/a'} | ${summary.totalBytes} |`,
    )).join('\n') || '| none | none | 0 | 0 | n/a | n/a | 0 |';
  const segmentPressureRows = Object.entries(report.services).map(([service, data]) => {
    const summary = data.gitSegmentSummary;
    return `| ${service} | ${summary.activeIngests?.maximum ?? 'n/a'} | ${summary.bufferedBytes?.maximum ?? 'n/a'} | ${summary.diskFreeBytes?.minimum ?? 'n/a'} | ${summary.ledgerUploading?.last ?? 'n/a'} | ${summary.ledgerReady?.last ?? 'n/a'} | ${summary.ledgerPublished?.last ?? 'n/a'} | ${summary.orphanCount?.maximum ?? 'n/a'} |`;
  }).join('\n');
  const compactionRows = Object.entries(report.services).map(([service, data]) => {
    const summary = data.compactionSummary;
    const outcomes = Object.entries(summary.outcomes).map(([name, count]) => `${name}:${count}`).join(', ') || 'none';
    return `| ${service} | ${summary.count} | ${outcomes} | ${summary.queueDelayMs?.p95 ?? 'n/a'} | ${summary.attempts?.maximum ?? 'n/a'} | ${summary.totalMs?.p95 ?? 'n/a'} |`;
  }).join('\n');
  const lockRows = Object.entries(report.services).flatMap(([service, data]) =>
    data.nativeLockSummary.map((row) =>
      `| ${service} | ${row.repositoryId} | ${row.operation} | ${row.outcome} | ${row.count} | ${row.beginUs?.p95 ?? 'n/a'} | ${row.waitUs?.p95 ?? 'n/a'} | ${row.waitUs?.p99 ?? 'n/a'} | ${row.holdUs?.p95 ?? 'n/a'} | ${row.holdUs?.p99 ?? 'n/a'} | ${row.queryUs?.p95 ?? 'n/a'} |`,
    )).join('\n');
  const objectRows = Object.entries(report.services).flatMap(([service, data]) =>
    Object.entries(data.objectStoreSummary).map(([operation, summary]) =>
      `| ${service} | ${operation} | ${summary.count} | ${summary.failures} | ${summary.elapsedUs?.p95 ?? 'n/a'} | ${summary.elapsedUs?.p99 ?? 'n/a'} | ${summary.requests} | ${summary.totalBytes} | ${summary.returnedBytes} | ${summary.serviceTimeMiBPerSecond ?? 'n/a'} |`,
    )).join('\n');
  const gitOperationRows = Object.entries(report.services).flatMap(([service, data]) =>
    Object.entries(data.gitOperationSummary).map(([operation, summary]) =>
      `| ${service} | ${operation} | ${summary.count} | ${summary.failures} | ${summary.durationMs?.p95 ?? 'n/a'} | ${summary.totalDurationMs} | ${summary.totalBytes} |`,
    )).join('\n');
  const materializationRows = Object.entries(report.services).flatMap(([service, data]) =>
    Object.entries(data.materializationSummary).map(([outcome, summary]) =>
      `| ${service} | ${outcome} | ${summary.count} | ${summary.durationMs?.p95 ?? 'n/a'} |`,
    )).join('\n');
  const resourceRows = Object.entries(report.services).map(([service, data]) => {
    const resources = data.resourceSummary;
    const cpu = resources.CPU_USAGE?.maximum ?? 'n/a';
    const rssMiB = resources.MEMORY_USAGE_GB?.maximum == null
      ? 'n/a'
      : round(resources.MEMORY_USAGE_GB.maximum * 1024, 2);
    return `| ${service} | ${cpu} | ${rssMiB} |`;
  }).join('\n');
  const rejectionRows = Object.entries(report.services).flatMap(([service, data]) =>
    Object.entries(data.capacityRejectionSummary).map(([operation, count]) =>
      `| ${service} | ${operation} | ${count} |`,
    )).join('\n') || '| none | none | 0 |';
  return `# Railway storage telemetry\n\nGenerated: ${report.generatedAt}\n\nRun label: ${report.runLabel}\n\nEnvironment: ${report.environment}\n\n${measuredRows ? `## Measured native writes

| Workload | Concurrency or rate | Logged/accepted commits | Compactions | Push p95 ms | Push p99 ms | Wait p95 µs | Hold p95 µs | Query p95 µs |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
${measuredRows}

Exclude stages with incomplete logs or missing maintenance. Check the log limit and clock skew if a query reached its cap or commit counts differ. A maintenance stage needs a committed compaction during its measurement window.

` : ''}## Native repository locks\n\n| Service | Repository | Operation | Outcome | Count | Begin p95 µs | Wait p95 µs | Wait p99 µs | Hold p95 µs | Hold p99 µs | Query p95 µs |\n|---|---|---|---|---:|---:|---:|---:|---:|---:|---:|\n${lockRows}\n\nBegin includes pool acquisition. Wait includes the advisory lock round trip. Hold ends at commit acknowledgement or when the client drops an unfinished transaction. Aborted holds exclude asynchronous rollback. Wait percentiles include cancelled lock attempts. Slab replacements, request merges, revision uploads and pin changes can also hold this lock without a timing event. Query time sums statement round trips while holding the lock and excludes commit. For maintenance runs, check for committed compact_inline events during the measured stage.\n\n## Git segment phases\n\n| Service | Kind/phase | Count | Failures | Duration p95 us | Blocked p95 us | Bytes |\n|---|---|---:|---:|---:|---:|---:|\n${segmentRows}\n\n## Git segment pressure and cleanup\n\n| Service | Peak active ingests | Peak buffered bytes | Minimum disk free bytes | Uploading last | Ready last | Published last | Peak orphans |\n|---|---:|---:|---:|---:|---:|---:|---:|\n${segmentPressureRows}\n\n## Git materialization outcomes\n\n| Service | Cache/path | Count | Duration p95 ms |\n|---|---|---:|---:|\n${materializationRows}\n\n## Git materialization phases\n\n| Service | Operation | Count | Failures | Duration p95 ms | Summed service ms | Bytes |\n|---|---|---:|---:|---:|---:|---:|\n${gitOperationRows}\n\n## Compaction scheduler\n\n| Service | Count | Outcomes | Queue delay p95 ms | Max attempts | Total p95 ms |\n|---|---:|---|---:|---:|---:|\n${compactionRows}\n\n## Capacity rejections\n\n| Service | Operation | Count |\n|---|---|---:|\n${rejectionRows}\n\n## Runtime resources\n\n| Service | Peak CPU cores | Peak RSS MiB |\n|---|---:|---:|\n${resourceRows}\n\n## Object storage\n\n| Service | Operation | Count | Failures | Latency p95 µs | Latency p99 µs | Requests | Transferred bytes | Returned blob bytes | Service-time MiB/s |\n|---|---|---:|---:|---:|---:|---:|---:|---:|---:|\n${objectRows}\n`;
}
