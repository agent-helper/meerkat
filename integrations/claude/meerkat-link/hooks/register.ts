import type { EngineInterface, Register } from 'claude-code'

// Reports when this session needs the person to Meerkat, which listens on a Unix socket, or
// on Windows on a named pipe. Observe-only: every handler passes the event on unchanged, and
// a failed report is dropped.

// Above this, a tool's input is replaced by a marker; the report only has to name the tool.
const MAX_TOOL_INPUT = 16 * 1024

type Where = { sock?: string; forwarder?: string; interactive?: boolean }

let where: Where | undefined
let sessionId = ''
let cwd = ''

// Claude's `$.http.fetch` refuses Windows device paths, so on Windows each report goes
// through Meerkat's forwarder in its config directory, `bin\meerkat-hook.exe`, which writes
// it to the pipe (and reads `MEERKAT_LINK_SOCKET` itself).
async function locate($: EngineInterface): Promise<Where> {
  if (where) return where
  const home = (await $.env.get('HOME')) ?? ''
  const windows = (await $.env.get('OS')) === 'Windows_NT'
  const appData = windows
    ? (await $.env.get('APPDATA')) || `${(await $.env.get('USERPROFILE')) ?? ''}\\AppData\\Roaming`
    : ''
  const fallback = windows ? `${appData}\\Meerkat` : `${home}/Library/Application Support/Meerkat`
  const directory = ((await $.env.get('MEERKAT_CONFIG_DIR')) || fallback).replace(/[/\\]+$/, '')
  where = {
    sock: windows ? undefined : (await $.env.get('MEERKAT_LINK_SOCKET')) || `${directory}/link.sock`,
    forwarder: windows ? `${directory}\\bin\\meerkat-hook.exe` : undefined,
  }
  return where
}

// The receiver tells events apart by hook_event_name, so it is set when the event lacks it.
// What a tool returned is never sent: Meerkat does not read it, and a large output could
// push the report over the receiver's 1 MiB limit.
function shape(name: string, e: object): Record<string, unknown> {
  const hook: Record<string, unknown> = { ...e }
  hook.hook_event_name ??= name
  // Failed tools and MCP results can include private output. Only the lifecycle
  // and the question text are needed by the Host.
  if (name === 'Elicitation' || name === 'ElicitationResult' || name === 'PostToolUseFailure') {
    const { session_id, cwd, agent_id } = hook
    return { hook_event_name: name, session_id, cwd, agent_id,
      ...(name === 'Elicitation' ? { message: hook.message } : {}) }
  }
  delete hook.tool_response
  const input = hook.tool_input
  if (input !== undefined && JSON.stringify(input).length > MAX_TOOL_INPUT) {
    hook.tool_input = { truncated: true }
  }
  return hook
}

// The forwarder's runs, one after another: each is a process of its own, which could
// otherwise overtake the one before.
let forwarding: Promise<unknown> = Promise.resolve()

// Fire and forget: the session never waits for Meerkat, or hears of its absence.
async function report($: EngineInterface, hook: Record<string, unknown>) {
  try {
    const at = await locate($)
    const body = JSON.stringify({ hook, interactive: at.interactive })
    const forwarder = at.forwarder
    if (forwarder) {
      forwarding = forwarding
        .then(() => $.process.run([forwarder, 'claude'], { stdin: body, timeoutMs: 3000 }))
        .catch(() => {})
      return
    }
    if (!at.sock) return
    void $.http
      .fetch('http://meerkat/v1/claude', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body,
        socketPath: at.sock,
      })
      .catch(() => {})
  } catch {}
}

export const register: Register = on => {
  on('session.start', async ($, e, next) => {
    const started = await next(e)
    try {
      const at = await locate($)
      at.interactive = e.isInteractive
      sessionId = await $.session.id()
      cwd = e.cwd
    } catch {}
    return started
  }).catch(($, e, next) => next(e))

  // A turn's end is the only sign of two things settings hooks never see: Esc while the
  // model works aborts the turn with no Stop (Interrupt), and Esc or No at a permission
  // prompt ends the main turn with nothing else, not even a Stop (TurnComplete). A
  // subagent's end is its SubagentStop, unless it was aborted. After /reload-plugins this
  // module runs without having heard session.start, so the session is read here when it
  // is not known yet.
  on('turn.complete', async ($, e, next) => {
    const done = await next(e)
    const aborted = e.reason === 'aborted'
    if (aborted || e.agentId === undefined) {
      try {
        sessionId ||= await $.session.id()
        cwd ||= await $.session.cwd()
        const hook: Record<string, unknown> = aborted
          ? { hook_event_name: 'Interrupt', session_id: sessionId, cwd }
          : { hook_event_name: 'TurnComplete', session_id: sessionId, cwd, reason: e.reason }
        if (e.agentId !== undefined) hook.agent_id = e.agentId
        if (sessionId) void report($, hook)
      } catch {}
    }
    return done
  }).catch(($, e, next) => next(e))

  on('classic.PermissionRequest', async ($, e, next) => {
    void report($, shape('PermissionRequest', e))
    return next(e)
  }).catch(($, e, next) => next(e))

  on('classic.Notification', async ($, e, next) => {
    void report($, shape('Notification', e))
    return next(e)
  }).catch(($, e, next) => next(e))

  on('classic.Stop', async ($, e, next) => {
    void report($, shape('Stop', e))
    return next(e)
  }).catch(($, e, next) => next(e))

  on('classic.StopFailure', async ($, e, next) => {
    void report($, shape('StopFailure', e))
    return next(e)
  }).catch(($, e, next) => next(e))

  on('classic.PostToolUseFailure', async ($, e, next) => {
    void report($, shape('PostToolUseFailure', e))
    return next(e)
  }).catch(($, e, next) => next(e))

  on('classic.Elicitation', async ($, e, next) => {
    void report($, shape('Elicitation', e))
    return next(e)
  }).catch(($, e, next) => next(e))

  on('classic.ElicitationResult', async ($, e, next) => {
    void report($, shape('ElicitationResult', e))
    return next(e)
  }).catch(($, e, next) => next(e))

  on('classic.PostToolUse', async ($, e, next) => {
    void report($, shape('PostToolUse', e))
    return next(e)
  }).catch(($, e, next) => next(e))

  on('classic.PermissionDenied', async ($, e, next) => {
    void report($, shape('PermissionDenied', e))
    return next(e)
  }).catch(($, e, next) => next(e))

  on('classic.UserPromptSubmit', async ($, e, next) => {
    void report($, shape('UserPromptSubmit', e))
    return next(e)
  }).catch(($, e, next) => next(e))

  // A subagent's end settles what it waited for; its other events carry its agent_id too.
  on('classic.SubagentStop', async ($, e, next) => {
    void report($, shape('SubagentStop', e))
    return next(e)
  }).catch(($, e, next) => next(e))

  on('classic.SessionEnd', async ($, e, next) => {
    void report($, shape('SessionEnd', e))
    return next(e)
  }).catch(($, e, next) => next(e))
}
