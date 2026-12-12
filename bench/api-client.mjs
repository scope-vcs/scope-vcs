export function repoPath(fixture) {
  return `/v1/repos/${encodeURIComponent(fixture.owner)}/${encodeURIComponent(fixture.repo)}`;
}

export function authEnvironment(url, token, extraHeaders = []) {
  const headers = [`Authorization: Bearer ${token}`, ...extraHeaders];
  return Object.fromEntries([
    ['GIT_CONFIG_COUNT', String(headers.length)],
    ...headers.flatMap((header, index) => [
      [`GIT_CONFIG_KEY_${index}`, `http.${url}.extraHeader`],
      [`GIT_CONFIG_VALUE_${index}`, header],
    ]),
  ]);
}

export async function apiJson(endpoint, token, path, { method, body, timeoutMs, detailBytes }) {
  const headers = { accept: 'application/json', authorization: `Bearer ${token}`, 'x-scope-cli-protocol': '5' };
  if (body) headers['content-type'] = 'application/json';
  const verb = method || 'GET';
  const response = await fetch(`${endpoint}${path}`, {
    method: verb, headers, body: body ? JSON.stringify(body) : undefined, signal: AbortSignal.timeout(timeoutMs),
  });
  const text = await response.text();
  if (!response.ok) throw new Error(`${verb} ${path}: HTTP ${response.status} ${text.slice(0, detailBytes)}`);
  return text ? JSON.parse(text) : null;
}

export async function ready(endpoints, timeoutMs, notReady) {
  for (const endpoint of endpoints) {
    const response = await fetch(`${endpoint}/readyz`, { signal: AbortSignal.timeout(timeoutMs) });
    if (!response.ok) throw new Error(`${notReady(endpoint)}: HTTP ${response.status}`);
  }
}
