import { execFileSync } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import http from 'node:http';
import https from 'node:https';

export async function startCredentialProxy(settings) {
  const upstream = new URL(settings.env?.ANTHROPIC_BASE_URL ?? 'https://api.anthropic.com');
  if (!settings.apiKeyHelper) throw new Error('Claude settings need an apiKeyHelper so the sandbox never holds a credential');
  const credential = execFileSync('sh', ['-c', settings.apiKeyHelper], { encoding: 'utf8' }).trim();
  const client = upstream.protocol === 'https:' ? https : http;
  const token = randomBytes(32).toString('hex');
  const stats = { requests: 0, limited: 0 };
  const server = http.createServer((request, response) => {
    const allowed = request.method === 'POST' && /^\/v1\/messages(\/count_tokens)?(\?|$)/.test(request.url);
    if (!allowed || request.headers.authorization !== `Bearer ${token}`) {
      response.writeHead(403);
      response.end();
      return;
    }
    stats.requests += 1;
    const headers = { ...request.headers, host: upstream.host, authorization: `Bearer ${credential}` };
    if (headers['x-api-key']) headers['x-api-key'] = credential;
    const forwarded = client.request({
      host: upstream.hostname, port: upstream.port || undefined, path: request.url, method: request.method, headers,
    }, (answer) => {
      if (answer.statusCode === 429) stats.limited += 1;
      response.writeHead(answer.statusCode, answer.headers);
      answer.pipe(response);
    });
    forwarded.on('error', (error) => { response.writeHead(502); response.end(error.message); });
    request.pipe(forwarded);
  });
  await new Promise((ready) => server.listen(0, '127.0.0.1', ready));
  return { token, url: `http://127.0.0.1:${server.address().port}`, stats, close: () => server.close() };
}
