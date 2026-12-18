// Offline Engine boundary tests of the report-only mod. No CLI process, model, or user
// configuration is used.
import { test } from 'node:test'
import assert from 'node:assert/strict'
let instance = 0
const tick = () => new Promise(resolve => setImmediate(resolve))
const settle = async () => { for (let i = 0; i < 4; i++) await tick() }
const CLASSIC = ['PostToolUseFailure', 'Elicitation', 'ElicitationResult', 'PermissionRequest', 'Notification', 'Stop', 'StopFailure', 'PostToolUse', 'PermissionDenied', 'UserPromptSubmit', 'SubagentStop', 'SessionEnd']

// The mod as Claude Code runs it: a session that has started, its reports recorded.
async function harness(env = {}, fetch, run) {
  const { register } = await import(`../claude/meerkat-link/hooks/register.ts?test=${++instance}`)
  const hooks = new Map(), requests = [], runs = []
  const $ = {
    env: { get: async key => ({ HOME: '/home/lee', MEERKAT_LINK_SOCKET: '/tmp/link.sock', WEZTERM_PANE: '7', TERM_PROGRAM: 'WezTerm', ...env })[key] },
    session: { id: async () => 'session', cwd: async () => '/work' },
    http: { fetch: fetch ?? (async (url, opts) => { requests.push({ url, body: JSON.parse(opts.body), socketPath: opts.socketPath }); return { status: 204, text: '' } }) },
    process: { run: run ?? (async (argv, opts) => { runs.push({ argv, body: JSON.parse(opts.stdin), timeoutMs: opts.timeoutMs }); return { exitCode: 0, stdout: '' } }) },
  }
  register((name, handler) => { hooks.set(name, handler); return { catch: () => {} } })
  const fire = async (name, e = {}, result = { passed: name }) => {
    const next = async () => result
    next.signal = new AbortController().signal
    // An event the mod does not handle goes on as it came.
    const handler = hooks.get(name)
    const value = handler ? await handler($, e, next) : await next(e)
    await settle()
    return value
  }
  await fire('session.start', { cwd: '/work', isInteractive: true })
  return { requests, runs, fire }
}

test('reports each classic hook to link.sock and passes the event on unchanged', async () => {
  const h = await harness()
  for (const name of CLASSIC) {
    h.requests.length = 0
    const result = await h.fire(`classic.${name}`, { session_id: 'session', tool_name: 'Bash' })
    assert.deepEqual(result, { passed: `classic.${name}` }, name)
    assert.equal(h.requests.length, 1, name)
    const [{ url, body, socketPath }] = h.requests
    assert.ok(url.endsWith('/v1/claude'), url)
    assert.equal(socketPath, '/tmp/link.sock')
    assert.equal(body.hook.hook_event_name, name)
    assert.deepEqual([body.pane, body.term, body.interactive], [undefined, undefined, true])
  }
})

test('nothing but the reports is ever asked of Meerkat', async () => {
  const h = await harness()
  await h.fire('prompt.submit', { text: 'hi', origin: { kind: 'composer' } })
  await h.fire('turn.start', { turnId: 't' })
  await h.fire('classic.Stop', { session_id: 'session' })
  await h.fire('turn.complete', { turnId: 't', reason: 'answer' })
  assert.ok(h.requests.length > 0)
  assert.ok(h.requests.every(r => r.url.endsWith('/v1/claude')), JSON.stringify(h.requests.map(r => r.url)))
})

test('turn.complete reports TurnComplete, and Interrupt when aborted', async () => {
  const h = await harness()
  await h.fire('turn.complete', { turnId: 't', reason: 'answer' })
  await h.fire('turn.complete', { turnId: 't', reason: 'aborted' })
  await h.fire('turn.complete', { turnId: 's', agentId: 'a', reason: 'aborted' })
  // A subagent that finishes says so with its SubagentStop.
  await h.fire('turn.complete', { turnId: 's', agentId: 'a', reason: 'answer' })
  assert.deepEqual(h.requests.map(r => r.body.hook), [
    { hook_event_name: 'TurnComplete', session_id: 'session', cwd: '/work', reason: 'answer' },
    { hook_event_name: 'Interrupt', session_id: 'session', cwd: '/work' },
    { hook_event_name: 'Interrupt', session_id: 'session', cwd: '/work', agent_id: 'a' },
  ])
})

test('a PermissionRequest is never decided here', async () => {
  const h = await harness()
  const result = await h.fire('classic.PermissionRequest', { session_id: 'session', tool_name: 'Bash', tool_input: { command: 'ls' } }, { original: true })
  assert.deepEqual(result, { original: true })
  assert.equal(h.requests.length, 1)
  assert.equal(h.requests[0].body.hook.hook_event_name, 'PermissionRequest')
})

test('a failed report leaves the hook unaffected', async () => {
  const h = await harness({}, async () => { throw new Error('no Meerkat') })
  assert.deepEqual(await h.fire('classic.Stop', { session_id: 'session' }), { passed: 'classic.Stop' })
  assert.deepEqual(await h.fire('turn.complete', { turnId: 't', reason: 'aborted' }), { passed: 'turn.complete' })
})

test('large tool input is replaced by a marker and tool_response is never sent', async () => {
  const h = await harness()
  await h.fire('classic.PostToolUse', { session_id: 'session', tool_name: 'Write', tool_input: { content: 'x'.repeat(17 * 1024) }, tool_response: { ok: true } })
  const { hook } = h.requests[0].body
  assert.deepEqual(hook.tool_input, { truncated: true })
  assert.equal('tool_response' in hook, false)
})

test('the socket is found under the config directory or the default one', async () => {
  const configured = await harness({ MEERKAT_LINK_SOCKET: undefined, MEERKAT_CONFIG_DIR: '/cfg/' })
  await configured.fire('classic.Stop', { session_id: 'session' })
  assert.equal(configured.requests[0].socketPath, '/cfg/link.sock')
  const plain = await harness({ MEERKAT_LINK_SOCKET: undefined })
  await plain.fire('classic.Stop', { session_id: 'session' })
  assert.equal(plain.requests[0].socketPath, '/home/lee/Library/Application Support/Meerkat/link.sock')
})

const WINDOWS = { OS: 'Windows_NT', APPDATA: 'C:\\Users\\Lee\\AppData\\Roaming', MEERKAT_LINK_SOCKET: undefined }

test('on Windows each report goes through the forwarder, never fetch', async () => {
  const h = await harness(WINDOWS)
  for (const name of CLASSIC) await h.fire(`classic.${name}`, { session_id: 'session' })
  await h.fire('turn.complete', { turnId: 't', reason: 'aborted' })
  assert.deepEqual(h.requests, [])
  assert.equal(h.runs.length, CLASSIC.length + 1)
  for (const { argv, body, timeoutMs } of h.runs) {
    assert.deepEqual(argv, ['C:\\Users\\Lee\\AppData\\Roaming\\Meerkat\\bin\\meerkat-hook.exe', 'claude'])
    assert.deepEqual([body.pane, body.term, body.interactive], [undefined, undefined, true])
    assert.ok(timeoutMs > 0)
  }
  assert.deepEqual(h.runs.map(r => r.body.hook.hook_event_name), [...CLASSIC, 'Interrupt'])
})

test('on Windows the forwarder is found under the config directory', async () => {
  const h = await harness({ ...WINDOWS, MEERKAT_CONFIG_DIR: 'D:\\cfg\\' })
  await h.fire('classic.Stop', { session_id: 'session' })
  assert.equal(h.runs[0].argv[0], 'D:\\cfg\\bin\\meerkat-hook.exe')
})

test('on Windows a report waits for the one before, and a failed one stops none', async () => {
  const order = []
  let release
  const first = new Promise(resolve => { release = resolve })
  const run = async (argv, opts) => {
    const name = JSON.parse(opts.stdin).hook.hook_event_name
    order.push(`start ${name}`)
    if (name === 'PermissionRequest') await first
    if (name === 'Notification') throw new Error('no Meerkat')
    order.push(`end ${name}`)
    return { exitCode: 0, stdout: '' }
  }
  const h = await harness(WINDOWS, undefined, run)
  await h.fire('classic.PermissionRequest', { session_id: 'session' })
  await h.fire('classic.Notification', { session_id: 'session' })
  await h.fire('classic.Stop', { session_id: 'session' })
  assert.deepEqual(order, ['start PermissionRequest'])
  release()
  await settle()
  assert.deepEqual(order, ['start PermissionRequest', 'end PermissionRequest', 'start Notification', 'start Stop', 'end Stop'])
})

test('MCP answers and failed tool output stay inside Claude', async () => {
  const h = await harness()
  for (const name of ['Elicitation', 'ElicitationResult', 'PostToolUseFailure']) {
    await h.fire('classic.' + name, {
      session_id: 's', agent_id: 'a', cwd: '/work', message: 'Choose',
      content: { answer: 'private' }, error: 'private', tool_input: 'private',
    })
    assert.deepEqual(h.requests.at(-1).body.hook, {
      hook_event_name: name, session_id: 's', agent_id: 'a', cwd: '/work',
      ...(name === 'Elicitation' ? { message: 'Choose' } : {}),
    })
  }
})
