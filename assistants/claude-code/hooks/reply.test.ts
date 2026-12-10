// SPDX-License-Identifier: GPL-3.0-only
import type { On, TurnCompleteInput, TurnCompleteResult } from 'claude-code'
import type { Engine } from 'claude-code/testing'
import { expect, mock, test } from 'claude-code/testing'

import { NOT_SPOKEN_TO, SPOKEN_NOTE } from './voice'

/** The engine's `turn.complete`, as a turn's end raises it. The test kit
 * carries the call; its types leave it out. */
type Turns = { complete: (e: TurnCompleteInput) => Promise<TurnCompleteResult> }

/** A spoken turn ends and its reply is read aloud: Super Voice answers the
 * reply with `answer`, speaks a while, then stops. The tools the plugin
 * called, in order. */
async function replyIsRead($: Engine, on: On, answer: Record<string, unknown>): Promise<string[]> {
  const asked: string[] = []
  const clock = mock.clock(on)
  on('session.id', () => ({ value: 'session-1' }))
  on('session.cwd', () => ({ value: '/home/user/project' }))
  let isSpeaking = true
  on('mcp.call', (_, e) => {
    asked.push(e.tool)
    const fields =
      e.tool === 'turn' && e.args.event === 'reply'
        ? answer
        : e.tool === 'status'
          ? { speaking: isSpeaking, listening: false, talk: true, autosend: true }
          : e.tool === 'listen'
            ? { transcription: '', no_speech: true }
            : {}
    return { value: { content: [{ type: 'text' as const, text: JSON.stringify(fields) }], isError: false } }
  })
  // As core answers a turn's end.
  on('turn.complete', (_, e) => ({ text: e.answer }))
  const state = new Map<string, { value: unknown; version: number }>()
  on('state.get', (_, e) => ({ value: state.get(e.key) ?? { value: undefined, version: 0 } }))
  on('state.set', (_, e) => {
    const version = (state.get(e.key)?.version ?? 0) + 1
    state.set(e.key, { value: e.value, version })
    return { value: { isSet: true, version } }
  })

  await ($.turn as unknown as Turns).complete({
    answer: 'Done. The build passes.',
    durationMs: 1000,
    isAborted: false,
    reason: 'answer',
    turnId: 'turn-1',
  } as TurnCompleteInput)
  await clock.settle()
  await clock.advance(1_000)
  isSpeaking = false
  await clock.advance(1_000)
  return asked
}

test('after a spoken reply is read aloud, the microphone opens', async ($, on) => {
  const asked = await replyIsRead($, on, { read: true })
  expect(asked).toContain('listen')
})

test('a reply Claude said needs no answer is read aloud, and the microphone stays closed', async ($, on) => {
  const asked = await replyIsRead($, on, { read: true, no_answer_needed: true })
  expect(asked).toContain('status')
  expect(asked).not.toContain('listen')
})

/** A conversation with Super Voice as it keeps a session's turn: a prompt
 * is spoken unless the plugin says it was typed, and a reply is read aloud
 * when it answers a spoken prompt sent since the last reply. Talk hears
 * `heard`. What the plugin tells Super Voice is kept. */
function conversation($: Engine, on: On, heard = '') {
  const clock = mock.clock(on)
  on('session.id', () => ({ value: 'session-1' }))
  on('session.cwd', () => ({ value: '/home/user/project' }))
  const asked: string[] = []
  const prompts: Record<string, unknown>[] = []
  const replies: { text: unknown; read: boolean }[] = []
  let isSpoken = false
  let isPrompted = false
  let isSpeaking = false
  on('mcp.call', (_, e) => {
    asked.push(e.tool)
    let fields: Record<string, unknown> = {}
    if (e.tool === 'turn' && e.args.event === 'prompt') {
      prompts.push(e.args)
      isSpoken = e.args.spoken !== false
      isPrompted = true
      fields = { spoken: isSpoken }
    } else if (e.tool === 'turn' && e.args.event === 'reply') {
      const read = isSpoken && isPrompted
      isPrompted = false
      isSpeaking = read
      replies.push({ text: e.args.text, read })
      fields = { read }
    } else if (e.tool === 'status') {
      fields = { speaking: isSpeaking, listening: false, talk: true, autosend: true }
    } else if (e.tool === 'listen') {
      fields = { transcription: heard, no_speech: !heard }
      return {
        value: {
          content: [{ type: 'text' as const, text: JSON.stringify(fields) }],
          structuredContent: fields,
          isError: false,
        },
      }
    }
    return { value: { content: [{ type: 'text' as const, text: JSON.stringify(fields) }], isError: false } }
  })
  const sent: { text: string; context?: readonly string[] }[] = []
  on('prompt.submit', (_, e) => {
    sent.push({ text: e.text, context: e.context })
    return { text: e.text, context: e.context, origin: e.origin }
  })
  on('turn.complete', (_, e) => ({ text: e.answer }))
  const state = new Map<string, { value: unknown; version: number }>()
  on('state.get', (_, e) => ({ value: state.get(e.key) ?? { value: undefined, version: 0 } }))
  on('state.set', (_, e) => {
    const version = (state.get(e.key)?.version ?? 0) + 1
    state.set(e.key, { value: e.value, version })
    return { value: { isSet: true, version } }
  })
  /** The main turn ends with `answer`; a reply read plays a second, then
   * ends. Whether the microphone opened after it. */
  const turnEnds = async (answer: string, turnId: string): Promise<boolean> => {
    const before = asked.filter(tool => tool === 'listen').length
    await ($.turn as unknown as Turns).complete({
      answer,
      durationMs: 1000,
      isAborted: false,
      reason: 'answer',
      turnId,
    } as TurnCompleteInput)
    await clock.settle()
    await clock.advance(1_000)
    isSpeaking = false
    await clock.advance(11_000)
    return asked.filter(tool => tool === 'listen').length > before
  }
  return { clock, asked, prompts, replies, sent, turnEnds }
}

const NOTIFICATION =
  '<task-notification>\n<task-id>b0ther</task-id>\n<status>completed</status>\n</task-notification>'
const SPEAK = 'mcp__plugin_super-voice_voice__speak'

test("a turn Claude Code starts for a background task's end is typed, though the one before was spoken", async ($, on) => {
  const { prompts, replies, sent, turnEnds } = conversation($, on)

  await $.prompt.submit({ text: 'Run the tests.', wait: false, origin: { kind: 'composer' } })
  expect(await turnEnds('The tests pass.', 'turn-1')).toBe(true)

  // The session went idle, and the task's end starts a turn of its own.
  await $.prompt.submit({ text: NOTIFICATION, wait: false, origin: { kind: 'task-notification' } })
  const speak = await $.tool.call({ tool: SPEAK, text: 'Done.' })
  const opens = await turnEnds('No response requested.', 'turn-2')

  expect(prompts.at(-1)).toEqual(
    expect.objectContaining({ event: 'prompt', text: NOTIFICATION, spoken: false }),
  )
  // Claude reads no spoken note, and may not speak.
  expect(sent.at(-1)).toEqual({ text: NOTIFICATION, context: undefined })
  expect((speak as { deny?: string }).deny).toBe(NOT_SPOKEN_TO)
  expect(replies).toEqual([
    { text: 'The tests pass.', read: true },
    { text: 'No response requested.', read: false },
  ])
  expect(opens).toBe(false)
})

test("a background task's end delivered into a spoken turn leaves it spoken", async ($, on) => {
  const { prompts, replies, turnEnds } = conversation($, on)
  let ran = false
  on('tool.call', { tool: SPEAK }, () => {
    ran = true
    return { result: 'ok' }
  })

  await $.prompt.submit({ text: 'Run the tests.', wait: false, origin: { kind: 'composer' } })
  await $.prompt.submit({
    text: NOTIFICATION,
    wait: false,
    origin: { kind: 'task-notification' },
    turnId: 'turn-1',
  })
  await $.tool.call({ tool: SPEAK, text: 'Still on it.' })
  const opens = await turnEnds('The tests pass.', 'turn-1')

  expect(prompts).toHaveLength(1)
  expect(ran).toBe(true)
  expect(replies).toEqual([{ text: 'The tests pass.', read: true }])
  expect(opens).toBe(true)
})

test('a spoken reply in several blocks is read whole, and the microphone opens after it', async ($, on) => {
  const { replies, turnEnds } = conversation($, on)
  const answer = 'The build passes.\n\nThe tests pass too.\n\n- 40 pass\n- 0 fail'

  await $.prompt.submit({ text: 'Run the tests.', wait: false, origin: { kind: 'composer' } })

  expect(await turnEnds(answer, 'turn-1')).toBe(true)
  expect(replies).toEqual([{ text: answer, read: true }])
})

test("Talk after a background task's turn is spoken again", async ($, on) => {
  const { clock, prompts, sent, turnEnds } = conversation($, on, 'Fix the bug.')
  const box = { text: '', cursor: 0 }
  on('prompt.read', () => ({ value: { ...box } }))
  on('prompt.fill', (_, e) => {
    box.text = e.text
    box.cursor = e.text.length
    return { isFilled: true, text: e.text, cursor: e.text.length }
  })
  const appended: unknown[] = []
  on('session.append', (_, e, next) => {
    appended.push(e.message)
    return next(e)
  })

  await $.prompt.submit({ text: NOTIFICATION, wait: false, origin: { kind: 'task-notification' } })
  expect(await turnEnds('No response requested.', 'turn-1')).toBe(false)

  // Talk hears the user, and its countdown sends their words.
  const ui = await $.ui.mount({
    plugin: 'super-voice',
    surface: 'terminal',
    component: 'AbovePrompt',
    props: { hasSurvey: false, isCollapsed: false, isWorking: false, maxRows: 10 },
  } as Parameters<typeof $.ui.mount>[0])
  await ui.press({ key: 'talk' })
  await clock.advance(10_000)

  expect(prompts.at(-1)).toEqual(
    expect.objectContaining({ event: 'prompt', text: 'Fix the bug.', spoken: true }),
  )
  expect(sent.at(-1)).toEqual(expect.objectContaining({ text: 'Fix the bug.' }))
  expect(JSON.stringify(appended)).toContain(SPOKEN_NOTE)
  await ui.unmount()
})
