import { parse } from '@babel/parser'

const ROUTES_WITHOUT_ROUTE_DATA = new Map([
  ['src/routes/$owner.$repo.requests.index.tsx', 'renders no server data'],
  ['src/routes/$owner.$repo.requests.$requestId.tsx', 'not yet migrated'],
  ['src/routes/$owner.$repo.requests.$requestId._discussion.tsx', 'not yet migrated'],
  ['src/routes/$owner.$repo.requests.$requestId._discussion.index.tsx', 'not yet migrated'],
  ['src/routes/$owner.$repo.requests.$requestId.changes.tsx', 'not yet migrated'],
  ['src/routes/$owner.$repo.runs.index.tsx', 'not yet migrated'],
  ['src/routes/$owner.$repo.runs.$runId.tsx', 'not yet migrated'],
  ['src/routes/$owner.$repo.settings.tsx', 'not yet migrated'],
  ['src/routes/$owner.$repo.updates.$entryId.tsx', 'not yet migrated'],
])

function walk(node, visit) {
  if (!node || typeof node !== 'object') return
  if (Array.isArray(node)) {
    for (const child of node) walk(child, visit)
    return
  }
  if (typeof node.type !== 'string') return
  visit(node)
  for (const [key, value] of Object.entries(node)) {
    if (key !== 'loc' && key !== 'extra' && key !== 'comments') walk(value, visit)
  }
}

function isRouteDataRoot(node) {
  while (node?.type === 'ParenthesizedExpression') node = node.expression
  if (node?.type !== 'JSXElement') return false
  const opening = node.openingElement
  if (opening.name.type !== 'JSXIdentifier' || opening.name.name !== 'RouteData') return false
  const loaded = opening.attributes.find((attribute) => attribute.type === 'JSXAttribute' && attribute.name.name === 'loaded')
  const expression = loaded?.value?.type === 'JSXExpressionContainer' ? loaded.value.expression : null
  return Boolean(expression) && expression.type !== 'NullLiteral'
    && !(expression.type === 'Identifier' && expression.name === 'undefined')
}

function returnsRouteData(fn) {
  if (fn?.body?.type !== 'BlockStatement') return isRouteDataRoot(fn?.body)
  const returns = []
  const visit = (node) => {
    if (!node || typeof node !== 'object') return
    if (Array.isArray(node)) return node.forEach(visit)
    if (/Function|ObjectMethod|ClassMethod/.test(node.type ?? '')) return
    if (node.type === 'ReturnStatement') returns.push(node.argument)
    for (const [key, value] of Object.entries(node)) if (key !== 'loc') visit(value)
  }
  fn.body.body.forEach(visit)
  return returns.length > 0 && returns.every(isRouteDataRoot)
}

function routeDataViolations(path, file) {
  if (!path.startsWith('src/routes/$owner.$repo') || ROUTES_WITHOUT_ROUTE_DATA.has(path)) return []
  const bindings = new Map()
  let options = null
  for (let statement of file.program.body) {
    if (statement.type === 'ExportNamedDeclaration' && statement.declaration) statement = statement.declaration
    if (statement.type === 'FunctionDeclaration' && statement.id) bindings.set(statement.id.name, statement)
    for (const declarator of statement.type === 'VariableDeclaration' ? statement.declarations : []) {
      if (declarator.id.type === 'Identifier' && declarator.init) bindings.set(declarator.id.name, declarator.init)
    }
  }
  walk(file.program, (node) => {
    if (node.type !== 'CallExpression' || node.callee.type !== 'CallExpression') return
    const factory = node.callee.callee
    if (factory.type === 'Identifier' && factory.name === 'createFileRoute') options = node.arguments[0]
  })
  const resolve = (node) => node?.type === 'Identifier' ? bindings.get(node.name) : node
  options = resolve(options)
  const property = (name) => options?.type === 'ObjectExpression'
    ? options.properties.find((candidate) => candidate.key?.name === name)
    : undefined
  const component = property('component')
  if (options?.type === 'ObjectExpression' && !component) return []
  const page = component?.type === 'ObjectMethod' ? component : resolve(component?.value)
  if (property('loader') && returnsRouteData(page)) return []
  return [`${path}: repository route must load its first-paint data in a loader and return its page inside <RouteData loaded={Route.useLoaderData()}> (src/lib/route-data.tsx)`]
}

function parseModule(source) {
  return parse(source, { sourceType: 'module', plugins: ['typescript', 'jsx'] })
}

function exportedNames(file) {
  const values = new Set()
  const functions = new Set()
  for (const node of file.program.body) {
    if (node.type !== 'ExportNamedDeclaration') continue
    for (const specifier of node.specifiers) {
      if (node.exportKind !== 'type' && specifier.exportKind !== 'type') {
        values.add(specifier.exported.name ?? specifier.exported.value)
      }
    }
    const declaration = node.declaration
    if (!declaration || declaration.declare) continue
    if (declaration.type === 'FunctionDeclaration' && declaration.id) {
      values.add(declaration.id.name)
      functions.add(declaration.id.name)
    }
    if (declaration.type === 'VariableDeclaration') {
      for (const declarator of declaration.declarations) {
        if (declarator.id.type === 'Identifier') values.add(declarator.id.name)
      }
    }
  }
  return { values, functions }
}

export function conventionViolations(path, source) {
  const file = parseModule(source)
  const { values, functions } = exportedNames(file)
  const violations = routeDataViolations(path, file)
  if (path.startsWith('src/routes/') && path.endsWith('.tsx') && !values.has('Route')) {
    violations.push(`${path}: route file must export Route`)
  }
  const match = /^src\/features\/(?:[^/]+\/)+([^/]+)-page\.tsx$/.exec(path)
  if (match) {
    const expected = match[1].split('-').map((part) => part[0].toUpperCase() + part.slice(1)).join('') + 'Page'
    if (!functions.has(expected)) violations.push(`${path}: feature page must export function ${expected}`)
  }
  return violations
}
