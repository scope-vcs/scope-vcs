import assert from 'node:assert/strict'
import { readdirSync, readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import test from 'node:test'
import { parse } from '@babel/parser'
import * as parsers from './request-inputs'

const request = { owner: 'scope', repo: 'vcs', request_id: 'req_1' }
const discussion = { ...request, discussion_id: 'discussion_1' }

test('request inputs reject non-objects and missing required identifiers', () => {
  for (const input of [null, undefined, [], 'request', 1, {}, { ...request, request_id: ' ' }, { ...request, request_id: 1 }]) {
    assert.throws(() => parsers.parseRequestParams(input))
  }
  assert.deepEqual(parsers.parseRequestParams({ ...request, extra: 'discard' }), request)
  assert.throws(() => parsers.parseDiscussionActionInput(request))
  assert.throws(() => parsers.parseLoadRequestRevisionDiffInput({ ...request, path: '/a' }))
})

test('files preserve significant whitespace and reject invalid path values', () => {
  assert.equal(parsers.parseRepoFileInput({ ...request, view: 'agent', path: '/ file ' }).path, '/ file ')
  for (const path of ['', ' ', null, 10, '/file\0name', 'x'.repeat(4097)]) {
    assert.throws(() => parsers.parseRepoFileInput({ ...request, view: 'agent', path }))
  }
  assert.throws(() => parsers.parseRepoFileInput({ ...request, path: '/file' }), /Unsupported view/)
  assert.equal(parsers.parseLoadRequestRevisionDiffInput({ ...request, budget: 'standard', revision_id: 'rev', commit_oid: 'oid', path: '/a' }).path, '/a')
})

test('dependency insight inputs validate profiles, moves, and request identifiers', () => {
  const repo = { owner: 'scope', repo: 'vcs' }
  assert.deepEqual(parsers.parseRepoDependencyReachabilityInput({ ...repo, profile: 'Production' }), { ...repo, profile: 'Production' })
  for (const profile of [undefined, 'production', 'Everything', 1]) {
    assert.throws(() => parsers.parseRepoDependencyReachabilityInput({ ...repo, profile }), /profile/)
  }
  assert.deepEqual(
    parsers.parseRepoDependencyWhatIfInput({ ...repo, moves: [{ extra: true, path: 'src/a.ts', target_view: 'internal' }] }),
    { ...repo, moves: [{ path: 'src/a.ts', target_view: 'internal' }] },
  )
  const move = { path: 'src/a.ts', target_view: 'internal' }
  for (const moves of [undefined, [], 'src/a.ts', Array.from({ length: 33 }, () => move)]) {
    assert.throws(() => parsers.parseRepoDependencyWhatIfInput({ ...repo, moves }), /moves/)
  }
  assert.throws(() => parsers.parseRepoDependencyWhatIfInput({ ...repo, moves: [{ path: '', target_view: 'internal' }] }))
  assert.throws(() => parsers.parseRepoDependencyWhatIfInput({ ...repo, moves: [{ path: 'a', target_view: 'Not A View' }] }))
  assert.deepEqual(parsers.parseRepoRequestDependencyDiffInput({ ...request, extra: 1 }), request)
})

test('pagination and booleans reject coercion, overflow, and invalid bounds', () => {
  for (const limit of [0, -1, 101, 1.5, NaN, Infinity, '25', null]) {
    assert.throws(() => parsers.parseLoadDiscussionsInput({ ...request, limit }))
  }
  for (const after of [-1, 0.1, Infinity, Number.MAX_SAFE_INTEGER + 1, '0', undefined]) {
    assert.throws(() => parsers.parseLoadDiscussionChangesInput({ ...request, after }))
  }
  assert.equal(parsers.parseLoadDiscussionChangesInput({ ...request, after: 0 }).after, 0)
  assert.equal(parsers.parseLoadDiscussionsInput({ ...request, limit: 100, include_revision_anchor: false }).limit, 100)
  assert.throws(() => parsers.parseLoadDiscussionsInput({ ...request, include_revision_anchor: 'false' }))
  assert.equal(parsers.parseLoadDiscussionsInput({ ...request, include_carried_line_anchors: true }).include_carried_line_anchors, true)
  assert.throws(() => parsers.parseLoadDiscussionsInput({ ...request, include_carried_line_anchors: 'true' }))
  assert.throws(() => parsers.parseLoadRepliesInput({ ...discussion, before: -1 }))
  assert.throws(() => parsers.parseMarkDiscussionReadInput({ ...discussion, through_position: '1' }))
  assert.throws(() => parsers.parseLoadDiscussionsInput({ ...request, cursor: {} }))
})

test('reply inputs preserve the explicit wait intent without coercion', () => {
  const input = {
    ...discussion,
    body_markdown: 'Please take another look.',
    client_reply_id: 'reply_1',
    reply_to_reply_id: null,
  }
  assert.equal(parsers.parseCreateReplyInput({ ...input, wait_after_reply: true }).wait_after_reply, true)
  assert.equal(parsers.parseCreateReplyInput({ ...input, wait_after_reply: false }).wait_after_reply, false)
  for (const wait_after_reply of [undefined, null, 0, 'false']) {
    assert.throws(() => parsers.parseCreateReplyInput({ ...input, wait_after_reply }))
  }
})

test('request actions validate the action and only require handles for invitee actions', () => {
  for (const action of ['close', 'leave', 'release_work', 'start_work', 'submit']) {
    assert.deepEqual(parsers.parseRequestActionInput({ ...request, action }), { ...request, action })
  }
  const close = { ...request, action: 'close', reason: 'not_planned' }
  assert.deepEqual(parsers.parseRequestActionInput(close), close)
  assert.throws(() => parsers.parseRequestActionInput({ ...close, reason: 'stale' }))
  const merge = { ...request, action: 'merge', expected_head_oid: 'a'.repeat(40) }
  assert.deepEqual(parsers.parseRequestActionInput(merge), merge)
  assert.throws(() => parsers.parseRequestActionInput({ ...request, action: 'merge' }))
  assert.throws(() => parsers.parseRequestActionInput({ ...merge, expected_head_oid: 'not-an-oid' }))
  for (const action of ['add_invitee', 'remove_invitee']) {
    assert.throws(() => parsers.parseRequestActionInput({ ...request, action }))
    assert.equal(parsers.parseRequestActionInput({ ...request, action, handle: 'adam' }).action, action)
  }
  assert.throws(() => parsers.parseRequestActionInput({ ...request, action: 'delete' }))
})

test('a check approval names the head the maintainer reviewed', () => {
  assert.deepEqual(
    parsers.parseApproveRequestChecksInput({
      ...request,
      expected_head_oid: 'a'.repeat(40),
      extra: 'discard',
    }),
    { ...request, expected_head_oid: 'a'.repeat(40) },
  )
  assert.throws(() => parsers.parseApproveRequestChecksInput(request))
  assert.throws(() =>
    parsers.parseApproveRequestChecksInput({ ...request, expected_head_oid: 'not-an-oid' }))
})

test('auto-merge actions preserve exact optimistic concurrency identifiers', () => {
  assert.deepEqual(
    parsers.parseAuthorizeRequestAutoMergeInput({
      ...request,
      expected_head_oid: 'a'.repeat(40),
      expected_revision_id: 'revision',
      extra: 'discard',
    }),
    {
      ...request,
      expected_head_oid: 'a'.repeat(40),
      expected_revision_id: 'revision',
    },
  )
  assert.deepEqual(
    parsers.parseCancelRequestAutoMergeInput({
      ...request,
      expected_intent_id: 'intent',
      extra: 'discard',
    }),
    { ...request, expected_intent_id: 'intent' },
  )
  for (const patch of [
    { expected_head_oid: '' },
    { expected_head_oid: null },
    { expected_revision_id: '' },
    { expected_revision_id: null },
  ]) {
    assert.throws(() => parsers.parseAuthorizeRequestAutoMergeInput({
      ...request,
      expected_head_oid: 'a'.repeat(40),
      expected_revision_id: 'revision',
      ...patch,
    }))
  }
  for (const expected_intent_id of ['', null, undefined]) {
    assert.throws(() => parsers.parseCancelRequestAutoMergeInput({
      ...request,
      expected_intent_id,
    }))
  }
})

test('ratings enforce integer scores and UTF-8 reason limits', () => {
  for (const score of [0, 6, 1.5, '5', NaN]) assert.throws(() => parsers.parseRateRequestInput({ ...request, score, reason: 'Good' }))
  assert.equal(parsers.parseRateRequestInput({ ...request, score: 5, reason: 'é'.repeat(512) }).score, 5)
  for (const reason of ['', ' ', 'é'.repeat(513)]) assert.throws(() => parsers.parseRateRequestInput({ ...request, score: 5, reason }))
})

test('discussion and reply payloads validate identifiers, anchors, and body byte limits', () => {
  const create = { ...request, anchor: null, client_discussion_id: 'client', body_markdown: '  hello\n' }
  assert.deepEqual(parsers.parseCreateDiscussionInput(create), create)
  assert.equal(parsers.parseCreateDiscussionInput({ ...create, body_markdown: 'é'.repeat(32768) }).body_markdown.length, 32768)
  for (const patch of [{ body_markdown: 'é'.repeat(32769) }, { body_markdown: ' ' }, { anchor: {} }, { client_discussion_id: 'x'.repeat(129) }]) {
    assert.throws(() => parsers.parseCreateDiscussionInput({ ...create, ...patch }))
  }
  const anchored = { ...create, anchor: { revision_id: 'rev', commit_oid: null, path: null, lines: null } }
  assert.deepEqual(parsers.parseCreateDiscussionInput(anchored), anchored)
  const lined = { ...create, anchor: { revision_id: 'rev', commit_oid: null, path: 'src/lib.rs', lines: { side: 'new', start_line: 7, end_line: 9 } } }
  assert.deepEqual(parsers.parseCreateDiscussionInput(lined), lined)
  for (const lines of [{ side: 'both', start_line: 1, end_line: 1 }, { side: 'old', start_line: 0, end_line: 1 }, { side: 'new', start_line: 5, end_line: 4 }]) {
    assert.throws(() => parsers.parseCreateDiscussionInput({ ...lined, anchor: { ...lined.anchor, lines } }))
  }
  const reply = {
    ...discussion,
    body_markdown: 'reply',
    client_reply_id: 'client',
    reply_to_reply_id: null,
    wait_after_reply: false,
  }
  assert.deepEqual(parsers.parseCreateReplyInput(reply), reply)
  assert.throws(() => parsers.parseCreateReplyInput({ ...reply, reply_to_reply_id: 1 }))
  assert.equal(parsers.parseUpdateDescriptionInput({ ...request, description_markdown: '', expected_description_markdown: 'old' }).description_markdown, '')
  assert.throws(() => parsers.parseUpdateDescriptionInput({ ...request, description_markdown: 'x'.repeat(256 * 1024 + 1), expected_description_markdown: 'old' }))
})

test('attachment inputs enforce generated transfer and media target shapes', () => {
  const prepare = {
    ...request,
    declared_media_type: 'image/png',
    filename: 'screen.png',
    operation_id: 'operation-one',
    sha256: 'a'.repeat(64),
    size_bytes: 42,
    target: { discussion_id: null, kind: 'Discussion' as const },
  }
  assert.deepEqual(parsers.parsePrepareAttachmentInput(prepare), prepare)
  for (const patch of [
    { size_bytes: -1 },
    { sha256: 42 },
    { target: { discussion_id: null, kind: 'Unknown' } },
  ]) {
    assert.throws(() => parsers.parsePrepareAttachmentInput({ ...prepare, ...patch }))
  }

  const finish = {
    ...request,
    attachment_id: 'attachment-one',
    parts: [{ part_number: 1, sha256: 'b'.repeat(64), size_bytes: 42 }],
    upload_id: 'upload-one',
  }
  assert.deepEqual(parsers.parseFinishAttachmentInput(finish), finish)
  assert.throws(() => parsers.parseFinishAttachmentInput({ ...finish, parts: [{ ...finish.parts[0], part_number: '1' }] }))
  assert.deepEqual(
    parsers.parseRetryAttachmentInput({ ...request, attachment_id: 'attachment-one', operation_id: 'retry-one' }),
    { ...request, attachment_id: 'attachment-one', operation_id: 'retry-one' },
  )
  assert.deepEqual(
    parsers.parseGrantAttachmentInput({ ...request, attachment_id: 'attachment-one', target: { kind: 'original' } }),
    { ...request, attachment_id: 'attachment-one', target: { kind: 'original' } },
  )
  assert.throws(() => parsers.parseGrantAttachmentInput({
    ...request,
    attachment_id: 'attachment-one',
    target: { kind: 'derivative' },
  }))
})

test('every route server function binds at most one validator, taken from an API input module', () => {
  const routesDir = resolve('src/routes')
  const routeFiles = readdirSync(routesDir).filter((name) => /\.tsx?$/.test(name))
  assert.ok(routeFiles.length > 0)
  let serverFunctionCount = 0

  for (const route of routeFiles) {
    const source = readFileSync(resolve(routesDir, route), 'utf8')
    if (!source.includes('createServerFn')) continue
    const file = parse(source, { sourceType: 'module', plugins: ['typescript', 'jsx'] })
    const serverFactories = new Set<string>()
    const apiImports = new Set<string>()
    for (const statement of file.program.body) {
      if (statement.type !== 'ImportDeclaration') continue
      const module = statement.source.value
      for (const binding of statement.specifiers) {
        if (binding.type !== 'ImportSpecifier' || binding.importKind === 'type') continue
        const imported = binding.imported.type === 'Identifier' ? binding.imported.name : binding.imported.value
        if (module === '@tanstack/react-start' && imported === 'createServerFn') serverFactories.add(binding.local.name)
        if (module.startsWith('@/api/')) apiImports.add(binding.local.name)
      }
    }

    const serverFunctions = file.program.body.flatMap(topLevelDeclarators).flatMap((declarator) => {
      const validatorCalls = serverFunctionValidatorCalls(declarator.init, serverFactories)
      return validatorCalls ? [{ declarator, validatorCalls }] : []
    })
    const factoryCalls = [...serverFactories].reduce(
      (count, name) => count + (source.match(new RegExp(`\\b${name}\\(`, 'g'))?.length ?? 0),
      0,
    )
    assert.equal(serverFunctions.length, factoryCalls, `${route}: server functions must be assigned to top-level variables`)

    const names = new Set<string>()
    for (const { declarator, validatorCalls } of serverFunctions) {
      const location = `${route}:${declarator.loc?.start.line}`
      assert.equal(declarator.id.type, 'Identifier', `${location}: server function needs an identifier name`)
      const name = declarator.id.name
      assert.ok(!names.has(name), `${location}: duplicate server function name`)
      names.add(name)
      assert.ok(validatorCalls.length <= 1, `${location}: server function binds more than one validator`)
      for (const validatorArguments of validatorCalls) {
        assert.equal(validatorArguments.length, 1, `${location}: validator needs one parser`)
        const [validator] = validatorArguments
        if (validator?.type === 'Identifier') {
          assert.ok(apiImports.has(validator.name), `${location}: validator ${validator.name} must be imported from an @/api input module`)
        }
      }
      serverFunctionCount += 1
    }
  }
  assert.ok(serverFunctionCount > 0)
})

type ModuleStatement = ReturnType<typeof parse>['program']['body'][number]
type VariableDeclarator = Extract<ModuleStatement, { type: 'VariableDeclaration' }>['declarations'][number]
type Expression = NonNullable<VariableDeclarator['init']>
type CallExpression = Extract<Expression, { type: 'CallExpression' }>
type ChainNode = Expression | Extract<Expression, { type: 'MemberExpression' }>['object']

function topLevelDeclarators(statement: ModuleStatement): VariableDeclarator[] {
  if (statement.type === 'VariableDeclaration') return statement.declarations
  if (statement.type === 'ExportNamedDeclaration' && statement.declaration?.type === 'VariableDeclaration') {
    return statement.declaration.declarations
  }
  return []
}

function serverFunctionValidatorCalls(
  expression: Expression | null | undefined,
  serverFactories: ReadonlySet<string>,
): CallExpression['arguments'][] | null {
  const validatorCalls: CallExpression['arguments'][] = []
  let current: ChainNode | null | undefined = expression
  while (current?.type === 'CallExpression') {
    const callee: CallExpression['callee'] = current.callee
    if (callee.type === 'Identifier') return serverFactories.has(callee.name) ? validatorCalls : null
    if (callee.type !== 'MemberExpression') return null
    if (callee.property.type === 'Identifier' && callee.property.name === 'validator') {
      validatorCalls.push(current.arguments)
    }
    current = callee.object
  }
  return null
}
