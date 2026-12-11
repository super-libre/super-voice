// SPDX-License-Identifier: GPL-3.0-only
//
// The server part: the focus claim the TUI part asks for, and the model's
// `context` call. OpenCode's plugin modules are stood in for, as only
// OpenCode gives them to the plugin, and so is the connection to Super Voice.
import { expect, mock, test } from 'bun:test'

/** Each call the plugin made to Super Voice. */
const calls: Array<{ tool: string; args: Record<string, unknown> }> = []
/** What Super Voice answers a call, by its tool and arguments. */
let answerOf: (tool: string, args: Record<string, unknown>) => unknown = () => ({})

mock.module('@opencode/plugin', () => ({ Plugin: { define: (plugin: unknown) => plugin } }))
mock.module('@opencode/plugin/rpc', () => ({ Rpc: { define: (rpc: unknown) => rpc } }))
mock.module('./mcp', () => ({
  readPluginVersion: async () => '0.3.1',
  SuperVoice: class {
    async call(tool: string, args: Record<string, unknown>) {
      calls.push({ tool, args })
      return { text: JSON.stringify(answerOf(tool, args)), isError: false }
    }
  },
}))

type Hook = (event: Record<string, unknown>) => unknown
type Handler = (input: unknown, context?: unknown) => Promise<unknown>

/** The server part, set up with a stand-in for OpenCode's context. The
 * session holds `messages`; `reads` counts how often it was read. */
async function startServer(
  messages: unknown[] = [],
  answers: (tool: string, args: Record<string, unknown>) => unknown = () => ({}),
  refuses = false,
) {
  const { default: plugin } = (await import('./server')) as unknown as {
    default: { setup: (ctx: unknown) => Promise<() => Promise<void>> }
  }
  calls.length = 0
  answerOf = answers
  /** The prompts the server part sent a session, as the user's. */
  const prompted: Record<string, unknown>[] = []
  /** The events the server part sent the TUI part, and what each said. */
  const emitted: string[] = []
  const sentToTui: Array<{ name: string; data: unknown }> = []
  const hooks = new Map<string, Hook>()
  let rpc: Record<string, Handler> = {}
  const session = { reads: 0, messages }
  const registered = { dispose: async () => {} }
  const hook = (domain: string) => async (name: string, callback: Hook) => {
    hooks.set(`${domain}.${name}`, callback)
    return registered
  }
  const ctx = {
    location: { directory: '/home/user/project' },
    mcp: {
      transform: async (callback: (editor: unknown) => void) => {
        callback({ get: () => ({ url: 'http://localhost/v1/mcp', headers: {} }) })
        return registered
      },
    },
    tool: {
      transform: async (callback: (editor: unknown) => void) => {
        callback({ remove: () => {} })
        return registered
      },
      hook: hook('tool'),
    },
    session: {
      hook: hook('session'),
      get: async () => ({ title: 'Rename agyCli' }),
      prompt: async (input: Record<string, unknown>) => {
        if (refuses) {
          throw new Error('Not now.')
        }
        prompted.push(input)
        return {}
      },
      context: async () => {
        session.reads += 1
        return session.messages
      },
    },
    permission: { hook: hook('permission') },
    rpc: {
      register: async (_: unknown, handlers: Record<string, Handler>) => {
        rpc = handlers
        const emit = async (name: string, data: unknown) => {
          emitted.push(name)
          sentToTui.push({ name, data })
        }
        return { ...registered, events: { emit } }
      },
    },
    event: {
      subscribe: ({ signal }: { signal: AbortSignal }) => ({
        async *[Symbol.asyncIterator]() {
          await new Promise(resolve => signal.addEventListener('abort', resolve))
        },
      }),
    },
  }
  const dispose = await plugin.setup(ctx)
  const run = (name: string, event: Record<string, unknown>) => hooks.get(name)!(event)
  const claims = () => calls.filter(call => call.tool === 'session' && call.args.event === 'focus')
  return { rpc: () => rpc, run, session, claims, emitted, sentToTui, prompted, dispose }
}

/** Let the server part's calls in flight settle. */
const settle = () => new Promise(resolve => setTimeout(resolve, 20))

/** Super Voice holds `waiting` for the folder's sessions, handed out once. */
function inboxHolds(waiting: Record<string, unknown>[]) {
  let held = waiting
  return (tool: string, args: Record<string, unknown>) => {
    if (tool === 'session' && args.event === 'inbox') {
      const messages = held
      held = []
      return { messages }
    }
    return {}
  }
}

/** What the server part said of each message it sent. */
const deliveries = () =>
  calls
    .filter(call => call.tool === 'session' && call.args.event === 'delivered')
    .map(call => ({ message: call.args.message, outcome: call.args.outcome }))

test("the focus claim carries the session and the terms of its last prompt and reply", async () => {
  const server = await startServer([
    { role: 'user', content: [{ type: 'text', text: 'Rename agyCli.' }] },
    { role: 'assistant', content: [{ type: 'text', text: 'Renamed it to agyHooks.' }] },
  ])
  // A session opened before the plugin started is read once.
  await server.rpc().focus({ sessionID: 's1' })
  await server.rpc().focus({ sessionID: 's1' })
  expect(server.session.reads).toBe(1)
  expect(server.claims()[0].args).toEqual({
    event: 'focus',
    terms: ['agyHooks', 'agyCli'],
    session: { id: 's1', folder: '/home/user/project', plugin_version: '0.3.1' },
  })
  await server.dispose()
})

test('a new prompt and its reply are what the next focus claim carries, read once a turn', async () => {
  const server = await startServer()
  await server.run('session.prompt', { sessionID: 's1', prompt: { text: 'Look at superVoiceTui.' }, metadata: {} })
  await server.rpc().focus({ sessionID: 's1' })
  expect(server.session.reads).toBe(0)
  expect(server.claims().at(-1)!.args.terms).toEqual(['superVoiceTui'])

  server.session.messages.push(
    { role: 'user', content: [{ type: 'text', text: 'Look at superVoiceTui.' }] },
    { role: 'assistant', content: [{ type: 'text', text: 'It calls FocusClaims.' }] },
  )
  await server.run('session.experimental.idle', { sessionID: 's1', background: [] })
  await server.rpc().focus({ sessionID: 's1' })
  await server.rpc().focus({ sessionID: 's1' })
  expect(server.session.reads).toBe(1)
  expect(server.claims().at(-1)!.args.terms).toEqual(['FocusClaims', 'superVoiceTui'])
  await server.dispose()
})

test("the focus claim's terms leave out the common words a list or heading capitalizes", async () => {
  const server = await startServer([
    { role: 'user', content: [{ type: 'text', text: 'What does it show?' }] },
    {
      role: 'assistant',
      content: [{ type: 'text', text: '## Show Who Is Talking\n\n- When it starts, Super Voice shows it.\n- The row lists who.' }],
    },
  ])
  await server.rpc().focus({ sessionID: 's1' })
  expect(server.claims().at(-1)!.args.terms).toEqual(['Super Voice'])
  await server.dispose()
})

test("the model's context call goes through in a typed turn, named as its session", async () => {
  const server = await startServer()
  await server.run('session.prompt', { sessionID: 's1', prompt: { text: 'Fix it.' }, metadata: {} })

  const context = { tool: 'super-voice_context', sessionID: 's1', input: { vocabulary: ['agyCli'] } }
  await server.run('tool.execute.before', context)
  expect(context.input).toEqual({
    vocabulary: ['agyCli'],
    session: { id: 's1', folder: '/home/user/project', name: 'Rename agyCli', plugin_version: '0.3.1' },
  })
  // `speak` is still refused in it.
  const speak = { tool: 'super-voice_speak', sessionID: 's1', input: { text: 'Done.' } }
  expect(() => server.run('tool.execute.before', speak)).toThrow()
  await server.dispose()
})

test("the model's context call runs without asking, and a refusal still refuses it", async () => {
  const server = await startServer()
  const evaluate = (action: string, effect: string) => {
    const event = { sessionID: 's1', action, resources: ['*'], effect }
    server.run('permission.evaluate', event)
    return event.effect
  }
  expect(evaluate('super-voice_context', 'ask')).toBe('allow')
  expect(evaluate('super-voice_context', 'deny')).toBe('deny')
  expect(evaluate('super-voice_speak', 'ask')).toBe('ask')
  expect(evaluate('shell', 'ask')).toBe('ask')
  await server.dispose()
})

test('a spoken reply the model said needs no answer is read, and the microphone stays closed after it', async () => {
  const server = await startServer([
    { role: 'user', content: [{ type: 'text', text: 'Run the tests.' }] },
    { role: 'assistant', content: [{ type: 'text', text: 'They all pass.' }] },
  ])
  let noAnswerNeeded = false
  answerOf = (tool, args) => {
    if (tool === 'turn' && args.event === 'prompt') {
      return { spoken: true }
    }
    if (tool === 'turn' && args.event === 'reply') {
      return noAnswerNeeded ? { read: true, no_answer_needed: true } : { read: true }
    }
    return {}
  }
  const conversation = async () =>
    ((await server.rpc().status({ sessionID: 's1' })) as { conversation: boolean }).conversation
  const turn = async () => {
    await server.run('session.prompt', { sessionID: 's1', prompt: { text: 'Run the tests.' }, metadata: {} })
    await server.run('session.experimental.idle', { sessionID: 's1', background: [] })
  }

  await turn()
  expect(server.emitted).toEqual(['replied'])
  expect(await conversation()).toBe(true)

  noAnswerNeeded = true
  await turn()
  expect(server.emitted).toEqual(['replied'])
  // 0 then only stops the reply, until the next prompt.
  expect(await conversation()).toBe(false)
  await server.run('session.prompt', { sessionID: 's1', prompt: { text: 'And lint?' }, metadata: {} })
  expect(await conversation()).toBe(true)
  await server.dispose()
})

test('status says when a spoken reply began to be read, until the next prompt, for a TUI the replied event misses', async () => {
  const server = await startServer([
    { role: 'user', content: [{ type: 'text', text: 'Hi.' }] },
    { role: 'assistant', content: [{ type: 'text', text: 'Hi there.' }] },
  ])
  let noAnswerNeeded = false
  answerOf = (tool, args) => {
    if (tool === 'turn' && args.event === 'prompt') {
      return { spoken: true }
    }
    if (tool === 'turn' && args.event === 'reply') {
      return noAnswerNeeded ? { read: true, no_answer_needed: true } : { read: true }
    }
    return {}
  }
  const replied = async (sessionID = 's1') =>
    ((await server.rpc().status({ sessionID })) as { replied?: number }).replied
  const prompt = () => server.run('session.prompt', { sessionID: 's1', prompt: { text: 'Hi.' }, metadata: {} })
  const idle = () => server.run('session.experimental.idle', { sessionID: 's1', background: [] })

  await prompt()
  expect(await replied()).toBeUndefined()
  const before = Date.now()
  await idle()
  const at = await replied()
  expect(at).toBeGreaterThanOrEqual(before)
  expect(at).toBeLessThanOrEqual(Date.now())
  // Another session's is its own.
  expect(await replied('s2')).toBeUndefined()

  await prompt()
  expect(await replied()).toBeUndefined()
  // A reply that needs no answer opens no microphone, so it is not told.
  noAnswerNeeded = true
  await idle()
  expect(await replied()).toBeUndefined()
  await server.dispose()
})

test("the folder's messages are taken at once, and each sent to its session as the user's prompt", async () => {
  const server = await startServer(
    [],
    inboxHolds([
      { id: 'msg_1', session: 's1', text: 'Run the tests.', spoken: true },
      { id: 'msg_2', session: 's2', text: 'And lint.', spoken: false },
    ]),
  )
  await settle()
  expect(calls[0]).toEqual({
    tool: 'session',
    args: {
      event: 'inbox',
      all_in_folder: true,
      wait: true,
      dictations: true,
      session: { folder: '/home/user/project', plugin_version: '0.3.1' },
    },
  })
  expect(server.prompted).toEqual([
    { sessionID: 's1', text: 'Run the tests.', metadata: { superVoice: { spoken: true } }, delivery: 'queue' },
    { sessionID: 's2', text: 'And lint.', delivery: 'queue' },
  ])
  expect(deliveries()).toEqual([
    { message: 'msg_1', outcome: 'sent' },
    { message: 'msg_2', outcome: 'sent' },
  ])
  await server.dispose()
})

test('a message OpenCode would not take is said refused', async () => {
  const server = await startServer([], inboxHolds([{ id: 'msg_1', session: 's1', text: 'Hi.', spoken: false }]), true)
  await settle()
  expect(server.prompted).toEqual([])
  expect(deliveries()).toEqual([{ message: 'msg_1', outcome: 'refused' }])
  await server.dispose()
})

test('a spoken prompt in a muted session carries no note for the model', async () => {
  const server = await startServer([], (tool, args) =>
    tool === 'turn' && args.event === 'prompt' ? { spoken: true, muted: true } : {},
  )
  const prompt = { sessionID: 's1', prompt: { text: 'Run the tests.' }, metadata: {} as Record<string, unknown> }
  await server.run('session.prompt', prompt)
  expect(prompt.metadata).toEqual({ superVoice: { spoken: true, muted: true } })
  const message = { role: 'user', content: [{ type: 'text', text: 'Run the tests.' }], metadata: prompt.metadata }
  const context = { messages: [message] }
  await server.run('session.context', context)
  expect(context.messages[0]).toBe(message)
  await server.dispose()
})

test('a dictation goes to the TUI part for the prompt, not to the session as a prompt', async () => {
  const server = await startServer(
    [],
    inboxHolds([{ id: 'msg_1', session: 's1', text: 'Fix the tests.', spoken: true, dictation: true, autosend: true }]),
  )
  await settle()
  expect(server.prompted).toEqual([])
  expect(server.sentToTui).toEqual([{ name: 'dictation', data: { id: 'msg_1', sessionID: 's1' } }])
  // The first TUI part to ask takes it; any other gets nothing.
  expect(await server.rpc().dictation({ id: 'msg_1' })).toEqual({ text: 'Fix the tests.', autosend: true })
  expect(await server.rpc().dictation({ id: 'msg_1' })).toEqual({})
  await server.rpc().placed({ id: 'msg_1', sessionID: 's1', placed: true })
  await server.rpc().placed({ id: 'msg_2', sessionID: 's1', placed: false })
  expect(deliveries()).toEqual([
    { message: 'msg_1', outcome: 'sent' },
    { message: 'msg_2', outcome: 'refused' },
  ])
  await server.dispose()
})

test('the plugin asks for messages again at once when Super Voice waited for them', async () => {
  let asked = 0
  const server = await startServer([], (tool, args) => {
    if (tool === 'session' && args.event === 'inbox') {
      asked += 1
      return asked === 1 ? { messages: [], waited: true } : { messages: [] }
    }
    return {}
  })
  await settle()
  expect(asked).toBe(2)
  await server.dispose()
})

test('a dictation the user does not let send by itself says so to the TUI part', async () => {
  const server = await startServer(
    [],
    inboxHolds([{ id: 'msg_1', session: 's1', text: 'Fix the tests.', spoken: true, dictation: true, autosend: false }]),
  )
  await settle()
  expect(await server.rpc().dictation({ id: 'msg_1' })).toEqual({ text: 'Fix the tests.', autosend: false })
  await server.dispose()
})

test('the status says whether a dictated prompt sends by itself, on until Super Voice says it is off', async () => {
  let autosend: boolean | undefined
  const server = await startServer([], tool =>
    tool === 'status' ? { speaking: false, talk: true, ...(autosend === undefined ? {} : { autosend }) } : {},
  )
  const sends = async () => ((await server.rpc().status({ sessionID: 's1' })) as { autosend: boolean }).autosend
  expect(await sends()).toBe(true)
  autosend = false
  expect(await sends()).toBe(false)
  await server.dispose()
})

test("a draft that holds the dictation makes the session's next prompt spoken when it holds those words", async () => {
  const server = await startServer([], (tool, args) =>
    tool === 'turn' && args.event === 'draft' ? { dictated: args.text === 'Fix the tests.' } : {},
  )
  const turns = () => calls.filter(call => call.tool === 'turn').map(call => call.args)
  expect(await server.rpc().draft({ sessionID: 's1', text: 'Fix the tests.' })).toEqual({ dictated: true })
  expect(turns().at(-1)).toEqual({
    event: 'draft',
    text: 'Fix the tests.',
    session: { id: 's1', folder: '/home/user/project', plugin_version: '0.3.1' },
  })
  // The match used the dictation up: the prompt says what the draft held.
  await server.run('session.prompt', { sessionID: 's1', prompt: { text: 'Fix the tests.' }, metadata: {} })
  expect(turns().at(-1)).toMatchObject({ event: 'prompt', text: 'Fix the tests.', heard: 'Fix the tests.' })
  // Once.
  await server.run('session.prompt', { sessionID: 's1', prompt: { text: 'Fix the tests.' }, metadata: {} })
  expect(turns().at(-1)!.heard).toBeUndefined()

  // A draft that does not hold it changes nothing.
  expect(await server.rpc().draft({ sessionID: 's1', text: 'Something typed.' })).toEqual({ dictated: false })
  await server.run('session.prompt', { sessionID: 's1', prompt: { text: 'Something typed.' }, metadata: {} })
  expect(turns().at(-1)!.heard).toBeUndefined()
  await server.dispose()
})

test('a dictation that asked Super Voice itself is no prompt to send', async () => {
  const server = await startServer([], (tool, args) =>
    tool === 'turn' && args.event === 'draft' ? { dictated: true, answered: 'Read it again.', failed: false } : {},
  )
  expect(await server.rpc().draft({ sessionID: 's1', text: 'Say that again.' })).toEqual({
    dictated: true,
    answered: 'Read it again.',
  })
  await server.run('session.prompt', { sessionID: 's1', prompt: { text: 'Say that again.' }, metadata: {} })
  const prompt = calls.filter(call => call.tool === 'turn').at(-1)!.args
  expect(prompt.event).toBe('prompt')
  expect(prompt.heard).toBeUndefined()
  await server.dispose()
})
