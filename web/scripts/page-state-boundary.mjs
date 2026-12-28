import { parse } from '@babel/parser'

const SHARED_ON_PURPOSE = {
  'src/analytics/browser-diagnostics.ts documentVitals': 'filled by browser events',
  'src/analytics/browser-diagnostics.ts webVitalsStarted': 'set by an effect',
  'src/analytics/diagnostics.ts documentRelease': 'set by an effect',
  'src/analytics/diagnostics.ts installations': 'filled by an effect',
  'src/analytics/diagnostics.ts pendingErrors': 'filled by browser errors',
  'src/analytics/diagnostics.ts pendingRunLogTimings': 'filled by an effect',
  'src/analytics/routes.ts routeDecisions': 'fixed names',
  'src/analytics/routes.ts routesByName': 'fixed names',
  'src/api/http.ts noContent': 'a validator',
  'src/components/entrance.tsx entrance': 'set when an element is attached',
  'src/components/markdown-link.tsx MARKDOWN_COMPONENTS': 'fixed components',
  'src/components/workspace-tab-model.ts emptyWorkspaceTabState': 'an empty starting value',
  'src/features/code-render/code-render-server.ts highlightRepoFile': 'keeps no results',
  'src/features/code-render/code-render-server.ts host': 'one renderer per process',
  'src/features/code-render/code-render-server.ts renderReviewFileDiff': 'results keyed by a hash of the whole text',
  'src/features/legal/legal-document-page.tsx legalMarkdown': 'fixed components',
  'src/features/markdown/markdown-drawing-server.ts drawShared': 'results keyed by a hash of the whole text and the address it is drawn for',
  'src/features/repo-detail/projection-scene.ts LAYOUT': 'a fixed drawing',
  'src/features/repo-detail/projection-scene.ts PINS': 'a fixed drawing',
  'src/features/repo-detail/projection-scene.ts reqSlot': 'a fixed drawing',
  'src/features/repo-detail/repo-home-data.ts standardHome': 'the fixed standard home',
  'src/features/repo-detail/repo-resource.ts repoResources': 'the resources, not their values',
  'src/features/repo-search/repository-search.tsx EMPTY_RESULTS': 'an empty starting value',
  'src/features/requests/attachments/request-attachment-drafts.ts cancelUploadsForDraft': 'one callback, set at import',
  'src/features/requests/attachments/request-attachment-upload.ts partUploadSlots': 'counts browser uploads',
  'src/features/requests/backlog/request-backlog-model.ts REQUEST_ASKS_SIDEBAR_QUERY': 'a fixed query',
  'src/features/requests/discussion/request-discussion-markdown.tsx defaultRequestMarkdown': 'fixed components',
  'src/features/requests/presentation/visual.tsx origin': 'configuration',
  'src/features/runs/github-workflow-run-detail-resource.ts fetchedAt': 'keyed by the response object itself',
  'src/features/runs/run-log-timing.ts runLogTimer': 'started by an effect',
  'src/lib/page-state.ts currentRequest': 'finds the request being answered',
  'src/lib/route-data.tsx checked': 'whether this is a development build',
  'src/lib/signed-out-clerk.ts loaded': 'a stand-in for Clerk that has no viewer',
  'src/lib/signed-out-clerk.ts statusListeners': 'a stand-in for Clerk that has no viewer',
  'src/lib/stale-build.ts sendServerFunction': 'sends browser requests',
  'src/lib/stale-build.ts staleBuild': 'set by a failed browser request',
  'src/lib/use-theme-type.ts chosenPreference': 'set by a click',
  'src/lib/use-unix-clock.ts clock': 'the time',
  'src/lib/viewer-state.ts resets': 'what to reset, not a viewer',
  'src/server/clerk-api-token.ts clerkApiTokens': 'keyed by session, viewer and template',
  'src/server/clerk-key-refresh-shutdown.ts globalThis': 'one callback, set at startup',
  'src/server/clerk-key-refresh.ts started': 'one timer per process',
  'src/server/cli-installer-scripts.ts posixInstallScript': 'a fixed script',
  'src/server/cli-installer-scripts.ts windowsInstallScript': 'a fixed script',
  'src/server/cli-protocol.ts lastProtocol': 'the API version',
  'src/server/cli-protocol.ts probes': 'the API version',
  'src/server/instrumentation.ts config': 'configuration',
  'src/server/instrumentation.ts loggerProvider': 'exports telemetry',
  'src/server/instrumentation.ts resource': 'configuration',
  'src/server/instrumentation.ts tracerProvider': 'exports telemetry',
  'src/server/log.ts logger': 'exports telemetry',
  'src/server/signed-out-answer-sharing.ts shareSignedOutAnswer': 'shares one answer among signed-out readers who asked the same before the work began, then drops it',
  'src/server/telemetry-shutdown.ts globalThis': 'one callback, set at startup',
}

const KEEPS_NOTHING = new Set([
  'Boolean', 'Number', 'String', 'Symbol.for', 'createCachedResource', 'createContext', 'createCsrfMiddleware', 'createFileRoute',
  'createIsomorphicFn', 'createMiddleware', 'createRepoResource', 'createRepositoryDependencyProjectionsResource',
  'createRepositoryDependencyResource', 'createRootRoute', 'createServerEntry', 'createServerFn', 'createStart', 'defineHandler', 'definePlugin',
  'getRouteApi', 'lazy', 'lazyRouteComponent', 'memo', 'perPage', 'withSlot', 'zonedFormatters',
])
const COPIES = /^(entries|filter|flatMap|freeze|from|fromEntries|join|keys|map|reduce|slice|sort|split|values)$/

const COLLECTION = /^(Map|Set|WeakMap|WeakSet)$/
const FIXED_INSTANCE = /^(Intl\.\w+|RegExp|TextDecoder|TextEncoder|URL)$/
const FIXED = /^(ArrowFunctionExpression|BigIntLiteral|BinaryExpression|BooleanLiteral|FunctionExpression|Identifier|JSXElement|JSXFragment|MemberExpression|NullLiteral|NumericLiteral|RegExpLiteral|StringLiteral|TemplateLiteral|UnaryExpression)$/
const WRITES = /^(add|copyWithin|delete|fill|pop|push|reverse|set|shift|sort|splice|unshift)$/
const FINDS = /^(at|find|findLast|get)$/
const WRITES_ITS_FIRST_ARGUMENT = /^(Object\.(assign|defineProperties|defineProperty|setPrototypeOf)|Reflect\.(defineProperty|deleteProperty|set))$/
const WRAPPER = /^(ParenthesizedExpression|TSAsExpression|TSNonNullExpression|TSSatisfiesExpression|TSTypeAssertion)$/

function unwrap(node) {
  while (WRAPPER.test(node?.type)) node = node.expression
  return node
}

function calledName(node) {
  const callee = unwrap(node)
  if (callee.type === 'Identifier') return callee.name
  if (callee.type === 'CallExpression') return calledName(callee.callee)
  if (callee.type !== 'MemberExpression') return callee.type
  const object = unwrap(callee.object)
  return object.type === 'Identifier' ? `${object.name}.${callee.property.name}` : calledName(object)
}

function methodName({ property }) {
  return property.name ?? property.value
}

function startsEmpty(node) {
  let empty = false
  walk(node, ({ type, callee, elements, properties }) => {
    if (type === 'NewExpression' && !FIXED_INSTANCE.test(calledName(callee))) empty = true
    if ((type === 'ArrayExpression' && elements.length === 0) || (type === 'ObjectExpression' && properties.length === 0)) empty = true
  })
  return empty
}

function writesToItself(node) {
  let writes = false
  walk(node, ({ type, left, argument }) => {
    const target = unwrap(type === 'AssignmentExpression' ? left : type === 'UpdateExpression' ? argument : null)
    if (target?.type === 'MemberExpression' && unwrap(target.object).type === 'ThisExpression') writes = true
  })
  return writes
}

function canChange(node, typedReadonly = false) {
  const value = unwrap(node)
  if (!value) return true
  if (FIXED.test(value.type)) return false
  switch (value.type) {
    case 'ArrayExpression':
      return (value.elements.length === 0 && !typedReadonly) || value.elements.some((item) => item && canChange(item.argument ?? item))
    case 'ObjectExpression':
      return (value.properties.length === 0 && !typedReadonly) || writesToItself(value)
        || value.properties.some((property) => property.type !== 'ObjectMethod' && canChange(property.argument ?? property.value))
    case 'ConditionalExpression': return canChange(value.consequent) || canChange(value.alternate)
    case 'LogicalExpression': return canChange(value.left) || canChange(value.right)
    case 'TaggedTemplateExpression': return calledName(value.tag) !== 'String.raw'
    case 'ClassExpression': return keepsStatics(value)
    case 'CallExpression': {
      if (KEEPS_NOTHING.has(calledName(value.callee))) return false
      const callee = unwrap(value.callee)
      return callee.type !== 'MemberExpression' || !COPIES.test(methodName(callee)) || startsEmpty(value)
    }
    case 'NewExpression': {
      const name = calledName(value.callee)
      if (FIXED_INSTANCE.test(name)) return false
      const [contents] = value.arguments
      return !COLLECTION.test(name) || (!typedReadonly && (!contents || canChange(contents)))
    }
    default: return true
  }
}

function keepsStatics({ body }) {
  return body.body.some((member) => member.type === 'StaticBlock'
    || (member.static && /Property$/.test(member.type) && (!member.readonly || canChange(member.value))))
}

function isTypedReadonly({ typeAnnotation }) {
  const type = typeAnnotation?.typeAnnotation
  return type?.operator === 'readonly' || /^Readonly/.test(type?.typeName?.name ?? '')
}

function moduleStatements(statements) {
  return statements.flatMap((node) => {
    switch (node?.type) {
      case 'ExportNamedDeclaration': return moduleStatements([node.declaration])
      case 'BlockStatement': return moduleStatements(node.body)
      case 'IfStatement': return moduleStatements([node.consequent, node.alternate])
      case 'TryStatement': return moduleStatements([node.block, node.handler?.body, node.finalizer])
      case 'ForStatement': case 'ForInStatement': case 'ForOfStatement': case 'WhileStatement': return moduleStatements([node.body])
      case 'LabeledStatement': case 'TSModuleDeclaration': return moduleStatements([node.body])
      case 'TSModuleBlock': return moduleStatements(node.body)
      default: return node ? [node] : []
    }
  })
}

function boundNames(pattern) {
  switch (pattern?.type) {
    case 'Identifier': return [pattern.name]
    case 'ArrayPattern': return pattern.elements.flatMap(boundNames)
    case 'ObjectPattern': return pattern.properties.flatMap((property) => boundNames(property.argument ?? property.value))
    case 'AssignmentPattern': return boundNames(pattern.left)
    default: return []
  }
}

function walk(node, visit) {
  if (Array.isArray(node)) {
    for (const child of node) walk(child, visit)
  } else if (typeof node?.type === 'string') {
    visit(node)
    for (const [key, value] of Object.entries(node)) if (key !== 'loc' && value && typeof value === 'object') walk(value, visit)
  }
}

function owner(node) {
  const value = unwrap(node)
  if (value?.type === 'Identifier') return value.name
  if (value?.type === 'MemberExpression') return owner(value.object)
  const callee = value?.type === 'CallExpression' ? unwrap(value.callee) : null
  return callee?.type === 'MemberExpression' && FINDS.test(methodName(callee)) ? owner(callee.object) : null
}

function writtenThrough(program, shared) {
  const written = new Map()
  const names = new Map([...shared].map((name) => [name, name]))
  const alias = (pattern, source) => {
    const from = names.get(owner(source))
    if (from) for (const name of boundNames(pattern)) if (!shared.has(name)) names.set(name, from)
  }
  walk(program, (node) => {
    if (node.type === 'VariableDeclarator') alias(node.id, node.init)
    if (node.type === 'AssignmentExpression') alias(node.left, node.right)
    if (node.type === 'ForOfStatement' && node.left.type === 'VariableDeclaration') alias(node.left.declarations[0].id, node.right)
  })
  const record = (target, node) => {
    const name = names.get(owner(target))
    if (name) written.set(name, written.get(name) ?? node.loc.start.line)
  }
  walk(program, (node) => {
    if (node.type === 'AssignmentExpression' && unwrap(node.left).type === 'MemberExpression') record(node.left, node)
    if (node.type === 'UpdateExpression' && unwrap(node.argument).type === 'MemberExpression') record(node.argument, node)
    if (node.type === 'UnaryExpression' && node.operator === 'delete') record(node.argument, node)
    if (node.type !== 'CallExpression') return
    const callee = unwrap(node.callee)
    if (WRITES_ITS_FIRST_ARGUMENT.test(calledName(callee))) record(node.arguments[0], node)
    if (callee.type === 'MemberExpression' && WRITES.test(methodName(callee))) record(callee.object, node)
  })
  return written
}

export function pageStateViolations(path, source) {
  const { program } = parse(source, { sourceType: 'module', plugins: ['typescript', 'jsx'] })
  const found = new Map()
  const shared = new Set(['globalThis', 'global', 'process'])
  for (const node of moduleStatements(program.body)) {
    if (node.type === 'ImportDeclaration') for (const { local } of node.specifiers) shared.add(local.name)
    if (/^(Class|Function)Declaration$/.test(node.type)) shared.add(node.id.name)
    if (node.type === 'ClassDeclaration' && keepsStatics(node)) found.set(node.id.name, node.loc.start.line)
    if (node.type === 'ExportDefaultDeclaration' && !/Declaration$/.test(node.declaration.type) && canChange(node.declaration)) found.set('default', node.loc.start.line)
    if (node.type !== 'VariableDeclaration' || node.declare) continue
    for (const { id, init, loc } of node.declarations) {
      const changes = node.kind !== 'const' || canChange(init, isTypedReadonly(id))
      for (const name of boundNames(id)) {
        shared.add(name)
        if (changes) found.set(name, loc.start.line)
      }
    }
  }
  for (const [name, line] of writtenThrough(program, shared)) if (!found.has(name)) found.set(name, line)
  return [...found]
    .filter(([name]) => !Object.hasOwn(SHARED_ON_PURPOSE, `${path} ${name}`))
    .map(([name, line]) => `${path}:${line}: ${name} can change and would be shared by every viewer on the server; keep it with perPage`)
}
