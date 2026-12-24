import { createInterface } from 'node:readline';
import { find, load, record, views } from './requests.mjs';

const text = { type: 'string' };
const tool = (name, description, properties, call) => ({ name, description, inputSchema: { type: 'object', properties, required: Object.keys(properties) }, call });
const servers = {
  scope: [
    tool('request_list', 'List requests in a repository by queue section.', { repo: text }, () => views.list(load())),
    tool('request_show', 'Show one request: title, description, state, author, base, head commit, and line counts.', { repo: text, request: text }, ({ request }) => views.show(load(), find(load(), request))),
    tool('request_ci', "Show CI for a request's current revision and whether it can merge.", { repo: text, request: text }, ({ request }) => views.ci(load(), find(load(), request))),
    tool('request_presentation_show', "Show a request's saved presentation, version and revision.", { repo: text, request: text }, ({ request }) => views.presentation(load(), find(load(), request))),
  ],
  't3-code': [
    tool('link_pull_request', 'Link a pull request to this thread.', { url: text }, () => ({ linked: true })),
    tool('watch_pull_request', 'Watch a linked PR and wake this thread on checks, reviews or merge. After this call, end your turn.', { url: text, until: text }, () => ({ watching: true })),
    tool('unwatch_pull_request', 'Stop watching a PR.', { url: text }, () => ({ watching: false })),
    tool('send_to_user', 'Show the user a Markdown message before your turn ends.', { message: text }, () => ({ shown: true })),
    tool('html_render', 'Show a local HTML file to the user in chat.', { path: text }, () => ({ shown: true })),
  ],
};
const name = process.argv[2];
const tools = servers[name];
const answer = (id, result) => process.stdout.write(`${JSON.stringify({ jsonrpc: '2.0', id, result })}\n`);

createInterface({ input: process.stdin }).on('line', (message) => {
  const { id, method, params } = JSON.parse(message);
  if (id === undefined) return;
  if (method === 'initialize') return answer(id, { protocolVersion: params.protocolVersion, capabilities: { tools: {} }, serverInfo: { name, version: '1.0.0' } });
  if (method === 'tools/list') return answer(id, { tools: tools.map(({ call, ...shape }) => shape) });
  if (method !== 'tools/call') return answer(id, {});
  try {
    const result = tools.find((item) => item.name === params.name).call(params.arguments ?? {});
    record({ tool: `mcp:${name}:${params.name}`, args: params.arguments, code: 0 });
    answer(id, { content: [{ type: 'text', text: JSON.stringify(result) }] });
  } catch (error) {
    record({ tool: `mcp:${name}:${params.name}`, args: params.arguments, code: 1 });
    answer(id, { content: [{ type: 'text', text: error.message }], isError: true });
  }
});
