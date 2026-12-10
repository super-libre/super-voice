// SPDX-License-Identifier: GPL-3.0-only
import type { On, TurnCompleteInput, TurnCompleteResult } from 'claude-code'
import type { Engine } from 'claude-code/testing'
import { expect, mock, test } from 'claude-code/testing'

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
