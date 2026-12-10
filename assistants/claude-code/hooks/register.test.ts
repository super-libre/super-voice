// SPDX-License-Identifier: GPL-3.0-only
import type { On } from 'claude-code'
import type { Engine } from 'claude-code/testing'
import { expect, mock, test } from 'claude-code/testing'

import { TAIL_BYTES, WIDE_TAIL_BYTES } from './title'
import { NOT_SPOKEN_TO, SPOKEN_NOTE } from './voice'

const SPEAK = 'mcp__plugin_super-voice_voice__speak'
const LISTEN = 'mcp__plugin_super-voice_voice__listen'

/** What a call the plugin refused tells Claude. */
function refusal(result: { deny?: string; text?: string; isError?: boolean }) {
  return result.deny ?? (result.isError ? result.text : undefined)
}

test("Claude's call in a typed turn is refused", async ($, on) => {
  let isRun = false
  on('tool.call', { tool: SPEAK }, () => {
    isRun = true
    return { result: 'ok' }
  })

  const result = await $.tool.call({ tool: SPEAK, text: 'Hello.' })

  expect(refusal(result)).toBe(NOT_SPOKEN_TO)
  expect(isRun).toBe(false)
})

test("Claude's call that names a session is refused", async ($, on) => {
  let isRun = false
  on('tool.call', { tool: SPEAK }, () => {
    isRun = true
    return { result: 'ok' }
  })

  const result = await $.tool.call({
    tool: SPEAK,
    text: 'Hello.',
    session: { id: 'another' },
  } as Parameters<typeof $.tool.call>[0])

  expect(refusal(result)).toMatch(/`session` is not an argument/)
  expect(isRun).toBe(false)
})

test("Claude's call in a spoken turn goes on as Claude made it", async ($, on) => {
  on('session.id', () => ({ value: 'session-1' }))
  on('session.cwd', () => ({ value: '/home/user/project' }))
  const told: { tool: string; args: Record<string, unknown> }[] = []
  on('mcp.call', (_, e) => {
    told.push({ tool: e.tool, args: e.args })
    const answer = e.tool === 'turn' ? { spoken: true } : {}
    return { value: { content: [{ type: 'text', text: JSON.stringify(answer) }] } }
  })
  const sent: (readonly string[] | undefined)[] = []
  on('prompt.submit', (_, e) => {
    sent.push(e.context)
    return { text: e.text, context: e.context, origin: e.origin }
  })
  const ran: unknown[] = []
  on('tool.call', { tool: SPEAK }, (_, e) => {
    ran.push(e)
    return { result: 'ok' }
  })

  await $.prompt.submit({ text: 'Read me the plan.', wait: false, origin: { kind: 'composer' } })
  const result = await $.tool.call({ tool: SPEAK, text: 'Here it is.' })

  expect(sent).toEqual([[SPOKEN_NOTE]])
  expect(refusal(result)).toBeUndefined()
  expect(ran).toEqual([expect.objectContaining({ tool: SPEAK, text: 'Here it is.' })])
  expect(ran[0]).not.toHaveProperty('session')
  // The plugin's own call named the session, which ties Claude Code's
  // connection to it.
  expect(told[0]).toEqual({
    tool: 'turn',
    args: expect.objectContaining({ event: 'prompt', session: expect.objectContaining({}) }),
  })
})

test('a prompt sent through Remote Control is typed, though the one before was spoken', async ($, on) => {
  on('session.id', () => ({ value: 'session-1' }))
  on('session.cwd', () => ({ value: '/home/user/project' }))
  const prompts: Record<string, unknown>[] = []
  on('mcp.call', (_, e) => {
    if (e.tool === 'turn') {
      prompts.push(e.args)
    }
    // Super Voice takes the plugin's word, and otherwise hears the prompt as
    // spoken.
    const answer = e.tool === 'turn' ? { spoken: e.args.spoken ?? true } : {}
    return { value: { content: [{ type: 'text', text: JSON.stringify(answer) }] } }
  })
  const sent: (readonly string[] | undefined)[] = []
  on('prompt.submit', (_, e) => {
    sent.push(e.context)
    return { text: e.text, context: e.context, origin: e.origin }
  })
  on('tool.call', { tool: SPEAK }, () => ({ result: 'ok' }))

  await $.prompt.submit({ text: 'Read me the plan.', wait: false, origin: { kind: 'composer' } })
  await $.prompt.submit({ text: 'Now the tests.', wait: false, origin: { kind: 'bridge' } })
  const result = await $.tool.call({ tool: SPEAK, text: 'Here they are.' })

  expect(sent).toEqual([[SPOKEN_NOTE], undefined])
  expect(prompts.at(-1)).toEqual(
    expect.objectContaining({ event: 'prompt', text: 'Now the tests.', spoken: false }),
  )
  expect(refusal(result)).toBe(NOT_SPOKEN_TO)
})

// Claude Code keeps a session's title beside its transcript.
const PROJECT = '/home/user/.claude/projects/-home-user-project'
const TRANSCRIPT = `${PROJECT}/session-1.jsonl`
const CUSTOM_TITLE = `${PROJECT}/session-1/custom-title.json`

test("the plugin's calls name the session by its title, read again with each prompt", async ($, on) => {
  on('session.id', () => ({ value: 'session-1' }))
  on('session.cwd', () => ({ value: '/home/user/project' }))
  on('session.info', () => ({ value: { transcriptPath: TRANSCRIPT } }))
  let customTitle = 'Super Voice macOS'
  const read: string[] = []
  on('fs.read', (_, e) => {
    read.push(e.path)
    return e.path === CUSTOM_TITLE
      ? { value: JSON.stringify({ customTitle, by: 'user' }) }
      : { deny: 'ENOENT' }
  })
  const sessions: unknown[] = []
  on('mcp.call', (_, e) => {
    sessions.push(e.args.session)
    return { value: { content: [{ type: 'text', text: '{}' }] } }
  })
  on('prompt.submit', (_, e) => ({ text: e.text, context: e.context, origin: e.origin }))

  await $.prompt.submit({ text: 'First.', wait: false, origin: { kind: 'composer' } })
  customTitle = 'Renamed'
  await $.prompt.submit({ text: 'Second.', wait: false, origin: { kind: 'composer' } })

  expect(sessions).toEqual([
    { id: 'session-1', folder: '/home/user/project', name: 'Super Voice macOS' },
    { id: 'session-1', folder: '/home/user/project', name: 'Renamed' },
  ])
  // custom-title.json alone, once a prompt: never the transcript. The
  // plugin's manifest, once, for its version.
  expect(read.filter(path => !path.endsWith(MANIFEST))).toEqual([CUSTOM_TITLE, CUSTOM_TITLE])
})

// The plugin's own manifest, under its folder.
const MANIFEST = '/.claude-plugin/plugin.json'

test("the plugin's calls say its version, as its manifest states it", async ($, on) => {
  on('session.id', () => ({ value: 'session-1' }))
  on('session.cwd', () => ({ value: '/home/user/project' }))
  on('session.info', () => ({ value: { transcriptPath: TRANSCRIPT } }))
  on('fs.stat', () => ({ deny: 'ENOENT' }))
  const read: string[] = []
  on('fs.read', (_, e) => {
    read.push(e.path)
    return e.path.endsWith(MANIFEST)
      ? { value: JSON.stringify({ name: 'super-voice', version: '0.3.1' }) }
      : { deny: 'ENOENT' }
  })
  const sessions: unknown[] = []
  on('mcp.call', (_, e) => {
    sessions.push(e.args.session)
    return { value: { content: [{ type: 'text', text: '{}' }] } }
  })
  on('prompt.submit', (_, e) => ({ text: e.text, context: e.context, origin: e.origin }))

  await $.prompt.submit({ text: 'First.', wait: false, origin: { kind: 'composer' } })
  await $.prompt.submit({ text: 'Second.', wait: false, origin: { kind: 'composer' } })

  expect(sessions).toEqual([
    { id: 'session-1', folder: '/home/user/project', plugin_version: '0.3.1' },
    { id: 'session-1', folder: '/home/user/project', plugin_version: '0.3.1' },
  ])
  // Read once a load, not on every call.
  expect(read.filter(path => path.endsWith(MANIFEST))).toHaveLength(1)
})

test("without custom-title.json, the session's title is read from its transcript's end, then wider", async ($, on) => {
  const size = WIDE_TAIL_BYTES * 2
  on('session.id', () => ({ value: 'session-1' }))
  on('session.cwd', () => ({ value: '/home/user/project' }))
  on('session.info', () => ({ value: { transcriptPath: TRANSCRIPT } }))
  on('fs.stat', () => ({ value: { kind: 'file', size, mtimeMs: 0, isLink: false } }))
  const ranges: { offset?: number; length?: number }[] = []
  on('fs.read', (_, e) => {
    if (e.path !== TRANSCRIPT) {
      return { deny: 'ENOENT' }
    }
    ranges.push({ offset: e.offset, length: e.length })
    if (e.length === TAIL_BYTES) {
      // The last turns were long: no title this near the end.
      return { value: `cut short"}\n${JSON.stringify({ type: 'assistant' })}\n` }
    }
    const rows = [
      { type: 'custom-title', customTitle: 'Super Voice macOS', sessionId: 'session-1' },
      { type: 'ai-title', aiTitle: 'Read aloud shortcut', sessionId: 'session-1' },
    ]
    return { value: `cut short"}\n${rows.map(row => JSON.stringify(row)).join('\n')}\n` }
  })
  const sessions: unknown[] = []
  on('mcp.call', (_, e) => {
    sessions.push(e.args.session)
    return { value: { content: [{ type: 'text', text: '{}' }] } }
  })
  on('prompt.submit', (_, e) => ({ text: e.text, context: e.context, origin: e.origin }))

  await $.prompt.submit({ text: 'Hello.', wait: false, origin: { kind: 'composer' } })

  expect(sessions).toEqual([
    { id: 'session-1', folder: '/home/user/project', name: 'Super Voice macOS' },
  ])
  expect(ranges).toEqual([
    { offset: size - TAIL_BYTES, length: TAIL_BYTES },
    { offset: size - WIDE_TAIL_BYTES, length: WIDE_TAIL_BYTES },
  ])
})

test("with no title to read, the plugin's calls name the session by its folder alone", async ($, on) => {
  on('session.id', () => ({ value: 'session-1' }))
  on('session.cwd', () => ({ value: '/home/user/project' }))
  on('session.info', () => ({ value: { transcriptPath: TRANSCRIPT } }))
  on('fs.read', () => ({ deny: 'ENOENT' }))
  on('fs.stat', () => ({ deny: 'ENOENT' }))
  const sessions: unknown[] = []
  on('mcp.call', (_, e) => {
    sessions.push(e.args.session)
    return { value: { content: [{ type: 'text', text: '{}' }] } }
  })
  on('prompt.submit', (_, e) => ({ text: e.text, context: e.context, origin: e.origin }))

  await $.prompt.submit({ text: 'Hello.', wait: false, origin: { kind: 'composer' } })

  expect(sessions).toEqual([{ id: 'session-1', folder: '/home/user/project' }])
})

const ABOVE_PROMPT = { plugin: 'super-voice', surface: 'terminal', component: 'AbovePrompt' } as const
const TASK = 'klk5xtabl'
const MOVED =
  `MCP tool "plugin:super-voice:voice/listen" is still running after 120s. It was moved to the ` +
  `background as task ${TASK} and keeps running; you'll receive a notification with the result ` +
  `when it completes. You can keep working in the meantime.`

test("Claude's listen that Claude Code moved to the background is not sent as the user's words", async ($, on) => {
  on('session.id', () => ({ value: 'session-1' }))
  on('session.cwd', () => ({ value: '/home/user/project' }))
  on('mcp.call', (_, e) => {
    const answer = e.tool === 'turn' ? { spoken: true } : {}
    return { value: { content: [{ type: 'text', text: JSON.stringify(answer) }] } }
  })
  const filled: string[] = []
  on('prompt.fill', (_, e) => {
    filled.push(e.text)
    return { isFilled: true, text: e.text, cursor: e.text.length }
  })
  const sent: string[] = []
  on('prompt.submit', (_, e) => {
    sent.push(e.text)
    return { text: e.text, context: e.context, origin: e.origin }
  })
  // As core answers: the result and its text.
  on('tool.run', { tool: LISTEN }, () => ({ result: MOVED, text: MOVED }))

  await $.prompt.submit({ text: 'Ask me something.', wait: false, origin: { kind: 'composer' } })
  const result = await $.tool.call({ tool: LISTEN })

  // Claude gets Claude Code's own notice back, and the box stays empty: the
  // words come later, as the task's notification.
  expect(refusal(result)).toBeUndefined()
  expect(filled).toEqual([])
  expect(sent).toEqual(['Ask me something.'])
})

test("Talk's recording that Claude Code moved to the background stops, and its end is kept from Claude", async ($, on) => {
  on('session.id', () => ({ value: 'session-1' }))
  on('session.cwd', () => ({ value: '/home/user/project' }))
  const told: string[] = []
  on('mcp.call', (_, e) => {
    told.push(e.tool)
    const text = e.tool === 'listen' ? MOVED : e.tool === 'status' ? '{}' : 'Stopped.'
    return { value: { content: [{ type: 'text', text }] } }
  })
  const filled: string[] = []
  on('prompt.fill', (_, e) => {
    filled.push(e.text)
    return { isFilled: true, text: e.text, cursor: e.text.length }
  })
  const sent: string[] = []
  on('prompt.submit', (_, e) => {
    sent.push(e.text)
    return { text: e.text, origin: e.origin }
  })

  const ui = await $.ui.mount({
    ...ABOVE_PROMPT,
    props: { hasSurvey: false, isCollapsed: false, isWorking: false, maxRows: 10 },
  } as Parameters<typeof $.ui.mount>[0])
  await ui.press({ key: 'talk' })

  // The recording is stopped once Claude Code has moved it, and nothing goes
  // in the box.
  expect(told.slice(-2)).toEqual(['listen', 'stop'])
  expect(filled).toEqual([])

  const other = await $.prompt.submit({
    text: '<task-notification>\n<task-id>b0ther</task-id>\n<status>completed</status>\n</task-notification>',
    wait: false,
    origin: { kind: 'task-notification' },
  })
  const ended = await $.prompt.submit({
    text: `<task-notification>\n<task-id>${TASK}</task-id>\n<status>completed</status>\n<result>Hello</result>\n</task-notification>`,
    wait: false,
    origin: { kind: 'task-notification' },
  })

  expect(other).not.toHaveProperty('drop')
  expect(ended).toHaveProperty('drop')
  expect(sent).toHaveLength(1)
  await ui.unmount()
})

test('only a prompt the user sends stops the reply being read', async ($, on) => {
  const clock = mock.clock(on)
  on('session.id', () => ({ value: 'session-1' }))
  on('session.cwd', () => ({ value: '/home/user/project' }))
  const told: string[] = []
  on('mcp.call', (_, e) => {
    told.push(e.tool)
    return { value: { content: [{ type: 'text', text: '{}' }] } }
  })
  on('prompt.submit', (_, e) => ({ text: e.text, origin: e.origin }))
  // The plugin's state, a reply being read aloud.
  const state = new Map<string, { value: unknown; version: number }>([
    ['isSpeaking', { value: true, version: 1 }],
  ])
  on('state.get', (_, e) => ({ value: state.get(e.key) ?? { value: undefined, version: 0 } }))
  on('state.set', (_, e) => {
    const version = (state.get(e.key)?.version ?? 0) + 1
    state.set(e.key, { value: e.value, version })
    return { value: { isSet: true, version } }
  })

  // A background task ends meanwhile: the reply goes on.
  await $.prompt.submit({
    text: '<task-notification>\n<task-id>b0ther</task-id>\n<status>completed</status>\n</task-notification>',
    wait: false,
    origin: { kind: 'task-notification' },
  })
  await clock.settle()
  expect(told).not.toContain('stop')

  await $.prompt.submit({ text: 'Next.', wait: false, origin: { kind: 'composer' } })
  await clock.settle()
  expect(told).toContain('stop')
})

/** Talk hears `words`; Super Voice counts the prompt that holds them as
 * spoken. What goes in the box and what is sent are kept. */
function talkHears(on: On, words: string) {
  on('session.id', () => ({ value: 'session-1' }))
  on('session.cwd', () => ({ value: '/home/user/project' }))
  on('mcp.call', (_, e) => {
    if (e.tool === 'listen') {
      // As Super Voice answers: the same JSON as the text and the structured result.
      const heard = { transcription: words, no_speech: false }
      return {
        value: {
          content: [{ type: 'text' as const, text: JSON.stringify(heard) }],
          structuredContent: heard,
        },
      }
    }
    const answer = JSON.stringify(e.tool === 'turn' ? { spoken: true } : {})
    return { value: { content: [{ type: 'text' as const, text: answer }] } }
  })
  const box = { text: '', cursor: 0 }
  on('prompt.read', () => ({ value: { ...box } }))
  const filled: string[] = []
  on('prompt.fill', (_, e) => {
    filled.push(e.text)
    box.text = e.text
    box.cursor = e.text.length
    return { isFilled: true, text: e.text, cursor: e.text.length }
  })
  // As core echoes it.
  on('session.stop', (_, e) => ({ isTurnRunning: e.isTurnRunning }))
  return { filled }
}

async function pressTalk($: Engine) {
  const ui = await $.ui.mount({
    ...ABOVE_PROMPT,
    props: { hasSurvey: false, isCollapsed: false, isWorking: false, maxRows: 10 },
  } as Parameters<typeof $.ui.mount>[0])
  await ui.press({ key: 'talk' })
  return ui
}

test("after the user's Stop, Talk's words wait for their Enter, and still count as spoken", async ($, on) => {
  const clock = mock.clock(on)
  const { filled } = talkHears(on, 'Fix the bug.')
  const sent: { text: string; kind: string; context?: readonly string[] }[] = []
  on('prompt.submit', (_, e) => {
    sent.push({ text: e.text, kind: e.origin.kind, context: e.context })
    return { text: e.text, context: e.context, origin: e.origin }
  })

  await $.session.stop({ isTurnRunning: true })
  const ui = await pressTalk($)
  await clock.advance(10_000)

  // Claude Code would refuse the plugin's prompt: the words stay in the box.
  expect(sent).toEqual([])
  expect(filled).toEqual(['Fix the bug.'])
  expect(JSON.stringify(await ui.drawn())).toContain('press Enter to send')

  await $.prompt.submit({ text: 'Fix the bug.', wait: false, origin: { kind: 'composer' } })

  expect(sent).toEqual([{ text: 'Fix the bug.', kind: 'composer', context: [SPOKEN_NOTE] }])
  await ui.unmount()
})

test('Talk\'s words that Claude Code refuses to send go back in the box for Enter', async ($, on) => {
  const clock = mock.clock(on)
  const { filled } = talkHears(on, 'Fix the bug.')
  const sent: { text: string; kind: string; context?: readonly string[] }[] = []
  on('prompt.submit', (_, e) => {
    if (e.origin.kind === 'plugin') {
      return { drop: 'A Stop stands.' }
    }
    sent.push({ text: e.text, kind: e.origin.kind, context: e.context })
    return { text: e.text, context: e.context, origin: e.origin }
  })

  const ui = await pressTalk($)
  await clock.advance(10_000)

  expect(filled).toEqual(['Fix the bug.', '', 'Fix the bug.'])
  expect(JSON.stringify(await ui.drawn())).toContain('press Enter to send')

  await $.prompt.submit({ text: 'Fix the bug.', wait: false, origin: { kind: 'composer' } })

  expect(sent).toEqual([{ text: 'Fix the bug.', kind: 'composer', context: [SPOKEN_NOTE] }])
  await ui.unmount()
})

/** Super Voice answers a turn with `answer` for `event`, and with `{}`
 * otherwise; what the plugin tells it is kept. The prompt box holds `box`. */
function superVoiceAnswers(on: On, event: string, answer: Record<string, unknown>, box: string) {
  on('session.id', () => ({ value: 'session-1' }))
  on('session.cwd', () => ({ value: '/home/user/project' }))
  const told: Record<string, unknown>[] = []
  on('mcp.call', (_, e) => {
    if (e.tool === 'turn') {
      told.push(e.args)
    }
    const said = e.tool === 'turn' && e.args.event === event ? answer : {}
    return { value: { content: [{ type: 'text' as const, text: JSON.stringify(said) }] } }
  })
  const shown = { text: box, cursor: box.length }
  on('prompt.read', () => ({ value: { ...shown } }))
  const filled: string[] = []
  on('prompt.fill', (_, e) => {
    filled.push(e.text)
    shown.text = e.text
    shown.cursor = e.text.length
    return { isFilled: true, text: e.text, cursor: e.text.length }
  })
  const sent: string[] = []
  on('prompt.submit', (_, e) => {
    sent.push(e.text)
    return { text: e.text, context: e.context, origin: e.origin }
  })
  return { told, filled, sent }
}

test('a dictation that asks Super Voice for the last reply again is cleared from the box, not sent', async ($, on) => {
  const clock = mock.clock(on)
  const { told, filled, sent } = superVoiceAnswers(
    on,
    'draft',
    { dictated: true, answered: 'Reading the last reply aloud.', failed: false },
    'Say that again.',
  )

  // As the composer applies it.
  on('prompt.edit', (_, e) => e)
  await $.prompt.edit({ text: 'Say that again.', inputText: '.', cursor: 15, start: 15, end: 15 } as Parameters<typeof $.prompt.edit>[0])
  await clock.advance(10_000)

  expect(told).toContainEqual(expect.objectContaining({ event: 'draft', text: 'Say that again.' }))
  expect(filled).toEqual([''])
  expect(sent).toEqual([])
})

test('a spoken prompt Super Voice answered itself never reaches Claude', async ($, on) => {
  const { told, sent } = superVoiceAnswers(
    on,
    'prompt',
    { spoken: false, answered: 'Reading the last reply aloud.', failed: false },
    '',
  )

  await $.prompt.submit({ text: 'Repeat.', wait: false, origin: { kind: 'composer' } })

  expect(told).toContainEqual(expect.objectContaining({ event: 'prompt', text: 'Repeat.' }))
  expect(sent).toEqual([])
})

test('Talk that heard no speech, by its code, says so and leaves the box empty', async ($, on) => {
  on('session.id', () => ({ value: 'session-1' }))
  on('session.cwd', () => ({ value: '/home/user/project' }))
  on('mcp.call', (_, e) => {
    if (e.tool === 'listen') {
      return {
        value: {
          content: [{ type: 'text' as const, text: '{"transcription":"","no_speech":true}' }],
          structuredContent: { transcription: '', no_speech: true },
        },
      }
    }
    return { value: { content: [{ type: 'text' as const, text: '{}' }] } }
  })
  const filled: string[] = []
  on('prompt.fill', (_, e) => {
    filled.push(e.text)
    return { isFilled: true, text: e.text, cursor: e.text.length }
  })
  const toasts: string[] = []
  on('ui.toast', (_, e) => {
    toasts.push(e.text)
    return { value: undefined }
  })

  const ui = await pressTalk($)

  expect(toasts).toEqual(['No speech heard.'])
  expect(filled).toEqual([])
  await ui.unmount()
})

test("Claude's listen that heard no speech, by its code, ends the turn with nothing in the box", async ($, on) => {
  on('session.id', () => ({ value: 'session-1' }))
  on('session.cwd', () => ({ value: '/home/user/project' }))
  on('mcp.call', (_, e) => {
    const answer = e.tool === 'turn' ? { spoken: true } : {}
    return { value: { content: [{ type: 'text', text: JSON.stringify(answer) }] } }
  })
  const filled: string[] = []
  on('prompt.fill', (_, e) => {
    filled.push(e.text)
    return { isFilled: true, text: e.text, cursor: e.text.length }
  })
  on('prompt.submit', (_, e) => ({ text: e.text, context: e.context, origin: e.origin }))
  // As a client that hands on the structured result as the text answers.
  const text = JSON.stringify({ transcription: '', no_speech: true })
  on('tool.run', { tool: LISTEN }, () => ({ result: text, text }))

  await $.prompt.submit({ text: 'Ask me something.', wait: false, origin: { kind: 'composer' } })
  const result = await $.tool.call({ tool: LISTEN })

  expect(refusal(result)).toBeUndefined()
  expect(filled).toEqual([])
})

test("Claude's listen puts the words in the box, not its JSON, and answers Claude with the box in JSON", async ($, on) => {
  mock.clock(on)
  on('session.id', () => ({ value: 'session-1' }))
  on('session.cwd', () => ({ value: '/home/user/project' }))
  on('mcp.call', (_, e) => {
    const answer = e.tool === 'turn' ? { spoken: true } : {}
    return { value: { content: [{ type: 'text', text: JSON.stringify(answer) }] } }
  })
  const box = { text: '', cursor: 0 }
  on('prompt.read', () => ({ value: { ...box } }))
  const filled: string[] = []
  on('prompt.fill', (_, e) => {
    filled.push(e.text)
    box.text = e.text
    box.cursor = e.text.length
    return { isFilled: true, text: e.text, cursor: e.text.length }
  })
  on('prompt.submit', (_, e) => ({ text: e.text, context: e.context, origin: e.origin }))
  on('process.run', () => ({ value: { code: 0, stdout: '', stderr: '' } }))
  // As Super Voice answers: the same JSON as the text and the structured result.
  const heard = { transcription: 'Fix the bug.', no_speech: false }
  const text = JSON.stringify(heard)
  on('tool.run', { tool: LISTEN }, () => ({
    result: { content: [{ type: 'text', text }], structuredContent: heard },
    text,
  }))

  await $.prompt.submit({ text: 'Ask me something.', wait: false, origin: { kind: 'composer' } })
  const answered = $.tool.call({ tool: LISTEN })
  // The box is filled as the hook goes on.
  for (let i = 0; i < 10_000 && filled.length === 0; i++) {
    await Promise.resolve()
  }
  expect(filled).toEqual(['Fix the bug.'])
  // The user edits the answer and sends it with Enter.
  await $.prompt.submit({ text: 'Fix the big bug.', wait: false, origin: { kind: 'composer' } })
  const result = await answered

  // Claude gets the box as the user sent it, in Super Voice's JSON.
  expect(refusal(result)).toBeUndefined()
  expect((result as { result?: unknown }).result).toBe(
    '{"transcription":"Fix the big bug.","no_speech":false}',
  )
})

/** A session that Super Voice holds `messages` for, as its check-in takes
 * them: what the plugin tells Super Voice is kept, as is what it sends
 * Claude Code and appends to the session. `refuses` makes Claude Code refuse
 * the plugin's prompts, as after the user's Stop. */
function messagesWaiting(
  on: On,
  messages: Record<string, unknown>[],
  options: { refuses?: boolean; muted?: boolean } = {},
) {
  on('session.id', () => ({ value: 'session-1' }))
  on('session.cwd', () => ({ value: '/home/user/project' }))
  on('mcp.connect', () => ({
    value: { isConnected: true as const, server: 'plugin:super-voice:voice' },
  }))
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  const told: Record<string, unknown>[] = []
  let waiting = messages
  on('mcp.call', (_, e) => {
    told.push({ tool: e.tool, ...e.args })
    let answer: Record<string, unknown> = {}
    if (e.tool === 'session' && e.args.event === 'inbox') {
      answer = { messages: waiting }
      waiting = []
    } else if (e.tool === 'turn' && e.args.event === 'prompt') {
      answer = options.muted ? { spoken: e.args.spoken, muted: true } : { spoken: e.args.spoken }
    }
    return { value: { content: [{ type: 'text' as const, text: JSON.stringify(answer) }] } }
  })
  const sent: { text: string; kind: string; context?: readonly string[] }[] = []
  on('prompt.submit', (_, e) => {
    if (options.refuses && e.origin.kind === 'plugin') {
      return { drop: 'A Stop stands.' }
    }
    sent.push({ text: e.text, kind: e.origin.kind, context: e.context })
    return { text: e.text, context: e.context, origin: e.origin }
  })
  const appended: unknown[] = []
  on('session.append', (_, e, next) => {
    appended.push(e.message)
    return next(e)
  })
  const delivered = () =>
    told
      .filter(call => call.tool === 'session' && call.event === 'delivered')
      .map(call => ({ message: call.message, outcome: call.outcome }))
  return { told, sent, appended, delivered }
}

test("a message Super Voice holds is sent as the user's spoken prompt, and said sent", async ($, on) => {
  mock.clock(on)
  const { told, sent, appended, delivered } = messagesWaiting(on, [
    { id: 'msg_1', session: 'session-1', text: 'Run the tests.', spoken: true },
  ])

  await $.session.start({ cwd: '/home/user/project', surface: null, isInteractive: true })
  await new Promise(resolve => setTimeout(resolve, 50))

  expect(sent).toEqual([expect.objectContaining({ text: 'Run the tests.' })])
  expect(JSON.stringify(appended)).toContain(SPOKEN_NOTE)
  expect(told).toContainEqual(
    expect.objectContaining({ tool: 'turn', event: 'prompt', text: 'Run the tests.', spoken: true }),
  )
  expect(delivered()).toEqual([{ message: 'msg_1', outcome: 'sent' }])
})

test('a message Claude Code refuses, as after a Stop, is said refused', async ($, on) => {
  mock.clock(on)
  const { sent, delivered } = messagesWaiting(
    on,
    [{ id: 'msg_1', session: 'session-1', text: 'Run the tests.', spoken: false }],
    { refuses: true },
  )

  await $.session.start({ cwd: '/home/user/project', surface: null, isInteractive: true })
  await new Promise(resolve => setTimeout(resolve, 50))

  expect(sent).toEqual([])
  expect(delivered()).toEqual([{ message: 'msg_1', outcome: 'refused' }])
})

test('a spoken message to a muted session gets no spoken note', async ($, on) => {
  mock.clock(on)
  const { sent, appended, delivered } = messagesWaiting(
    on,
    [{ id: 'msg_1', session: 'session-1', text: 'Run the tests.', spoken: true }],
    { muted: true },
  )

  await $.session.start({ cwd: '/home/user/project', surface: null, isInteractive: true })
  await new Promise(resolve => setTimeout(resolve, 50))

  expect(sent).toEqual([expect.objectContaining({ text: 'Run the tests.' })])
  expect(appended).toEqual([])
  expect(delivered()).toEqual([{ message: 'msg_1', outcome: 'sent' }])
})

test("a spoken prompt in a muted session goes to Claude without the spoken note", async ($, on) => {
  on('session.id', () => ({ value: 'session-1' }))
  on('session.cwd', () => ({ value: '/home/user/project' }))
  on('mcp.call', (_, e) => {
    const answer = e.tool === 'turn' ? { spoken: true, muted: true } : {}
    return { value: { content: [{ type: 'text', text: JSON.stringify(answer) }] } }
  })
  const sent: (readonly string[] | undefined)[] = []
  on('prompt.submit', (_, e) => {
    sent.push(e.context)
    return { text: e.text, context: e.context, origin: e.origin }
  })

  await $.prompt.submit({ text: 'Read me the plan.', wait: false, origin: { kind: 'composer' } })

  expect(sent).toEqual([undefined])
})

/** A session that Super Voice holds `messages` for, dictations among them,
 * whose prompt box holds `box` with the cursor at `cursor`: the box as the
 * plugin leaves it, what it tells Super Voice, and what it sends Claude Code.
 * Super Voice says it waited for the first `inbox` only, so the plugin asks
 * once more, and calls a draft dictated. */
function dictationsWaiting(
  on: On,
  messages: Record<string, unknown>[],
  box = '',
  cursor = box.length,
  options: { fills?: boolean } = {},
) {
  on('session.id', () => ({ value: 'session-1' }))
  on('session.cwd', () => ({ value: '/home/user/project' }))
  on('mcp.connect', () => ({
    value: { isConnected: true as const, server: 'plugin:super-voice:voice' },
  }))
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  const told: Record<string, unknown>[] = []
  let waiting: Record<string, unknown>[] | undefined = messages
  on('mcp.call', (_, e) => {
    told.push({ tool: e.tool, ...e.args })
    let answer: Record<string, unknown> = {}
    if (e.tool === 'session' && e.args.event === 'inbox') {
      answer = waiting === undefined ? { messages: [] } : { messages: waiting, waited: true }
      waiting = undefined
    } else if (e.tool === 'turn' && e.args.event === 'draft') {
      answer = { dictated: true }
    } else if (e.tool === 'turn' && e.args.event === 'prompt') {
      answer = { spoken: e.args.spoken }
    }
    return { value: { content: [{ type: 'text' as const, text: JSON.stringify(answer) }] } }
  })
  const shown = { text: box, cursor }
  on('prompt.read', () => ({ value: { ...shown } }))
  on('prompt.fill', (_, e) => {
    if (options.fills === false) {
      return { isFilled: false, text: shown.text, cursor: shown.cursor }
    }
    if (e.mode === 'insert') {
      shown.text = shown.text.slice(0, shown.cursor) + e.text + shown.text.slice(shown.cursor)
      shown.cursor = e.cursor ?? shown.cursor + e.text.length
    } else {
      shown.text = e.text
      shown.cursor = e.cursor ?? e.text.length
    }
    return { isFilled: true, text: shown.text, cursor: shown.cursor }
  })
  const sent: string[] = []
  on('prompt.submit', (_, e) => {
    sent.push(e.text)
    return { text: e.text, context: e.context, origin: e.origin }
  })
  const delivered = () =>
    told
      .filter(call => call.tool === 'session' && call.event === 'delivered')
      .map(call => ({ message: call.message, outcome: call.outcome }))
  const drafts = () => told.filter(call => call.tool === 'turn' && call.event === 'draft')
  return { told, shown, sent, delivered, drafts }
}

const DICTATED = { id: 'msg_1', session: 'session-1', text: 'Fix the tests.', spoken: true, dictation: true }

test('a dictation goes in the box at the cursor, and waits for Enter when it may not send by itself', async ($, on) => {
  const clock = mock.clock(on)
  const { told, shown, sent, delivered, drafts } = dictationsWaiting(
    on,
    [{ ...DICTATED, autosend: false }],
    'Look at this and that',
    'Look at this'.length,
  )

  await $.session.start({ cwd: '/home/user/project', surface: null, isInteractive: true })
  await new Promise(resolve => setTimeout(resolve, 50))
  await clock.advance(10_000)

  // The words typed on either side stay, spaced from it as typing would.
  expect(shown).toEqual({
    text: 'Look at this Fix the tests. and that',
    cursor: 'Look at this Fix the tests.'.length,
  })
  expect(delivered()).toEqual([{ message: 'msg_1', outcome: 'sent' }])
  // No countdown, and nothing sent.
  expect(drafts()).toEqual([])
  expect(sent).toEqual([])
  // It waited for messages, and asked again at once when Super Voice said
  // it had waited.
  const asks = told.filter(call => call.tool === 'session' && call.event === 'inbox')
  expect(asks.length).toBeGreaterThanOrEqual(2)
  expect(asks[0]).toEqual(expect.objectContaining({ wait: true, dictations: true }))
})

test('a dictation that may send by itself counts down after what the box held, and is sent as spoken', async ($, on) => {
  const clock = mock.clock(on)
  const { told, shown, sent, delivered, drafts } = dictationsWaiting(
    on,
    [{ ...DICTATED, autosend: true }],
    'I checked.',
  )

  await $.session.start({ cwd: '/home/user/project', surface: null, isInteractive: true })
  await new Promise(resolve => setTimeout(resolve, 50))

  expect(shown.text).toBe('I checked. Fix the tests.')
  expect(delivered()).toEqual([{ message: 'msg_1', outcome: 'sent' }])
  expect(drafts()).toEqual([expect.objectContaining({ text: 'I checked. Fix the tests.' })])
  expect(sent).toEqual([])

  await clock.advance(10_000)

  expect(sent).toEqual(['I checked. Fix the tests.'])
  expect(told).toContainEqual(
    expect.objectContaining({ tool: 'turn', event: 'prompt', text: 'I checked. Fix the tests.', spoken: true }),
  )
})

test('a dictation the box would not take is said refused, so Super Voice types it', async ($, on) => {
  mock.clock(on)
  const { delivered, sent } = dictationsWaiting(on, [{ ...DICTATED, autosend: true }], '', 0, { fills: false })

  await $.session.start({ cwd: '/home/user/project', surface: null, isInteractive: true })
  await new Promise(resolve => setTimeout(resolve, 50))

  expect(delivered()).toEqual([{ message: 'msg_1', outcome: 'refused' }])
  expect(sent).toEqual([])
})
