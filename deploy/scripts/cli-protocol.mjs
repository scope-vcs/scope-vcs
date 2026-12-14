import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

const contract = 'crates/scope-api-contract/src/cli_compatibility.rs';

function protocol(source) {
  const version = Number(/^pub const CLI_PROTOCOL_VERSION: u32 = (\d+);$/m.exec(source)?.[1]);
  if (!Number.isSafeInteger(version) || version < 1) throw new Error('Missing CLI protocol version.');
  return version;
}

export const candidateProtocol = protocol(readFileSync(new URL('../../' + contract, import.meta.url), 'utf8'));

function deployedProtocol(revision) {
  if (!/^[0-9a-f]{40}$/.test(revision)) return null;
  try {
    return protocol(execFileSync('git', ['show', revision + ':' + contract], { encoding: 'utf8' }));
  } catch {
    console.warn('Cannot establish the deployed API protocol. Stage both installers before switching the API.');
    return null;
  }
}

export function deferForProtocol(selected, current) {
  if (current === candidateProtocol) return false;
  if (!['api', 'web', 'cli-release'].every(component => selected.includes(component))) {
    throw new Error('Changing or unknown CLI protocol requires a web, API and CLI release. Run Release with scope all.');
  }
  return true;
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  const current = deployedProtocol(JSON.parse(process.env.DEPLOYED_REVISIONS).api);
  console.log('defer_api=' + deferForProtocol(JSON.parse(process.env.SCOPE_RELEASE_COMPONENTS), current));
}
