// SPDX-License-Identifier: GPL-3.0-only
//
// Where a dictation goes in the prompt, and that the TUI part still takes
// one after OpenCode's background service restarted under it, which ends
// the stream the server part's events come over. OpenCode's TUI modules are
// stood in for (`tui.stand-in.ts`), and so are the clock and its timers.
import { afterEach, beforeEach, expect, jest, test } from 'bun:test'

import { spacedAt } from './dictation'
import { RESUBSCRIBE_MAX_MS } from './events'
import { startTui } from './tui.stand-in'

beforeEach(() => jest.useFakeTimers())
afterEach(() => jest.useRealTimers())

test('a dictation in an empty prompt is its words alone', () => {
  expect(spacedAt('', '', 'Fix the tests.')).toBe('Fix the tests.')
})

test('a dictation after what the user typed is spaced from it, and keeps it', () => {
  expect(spacedAt('I checked.', '', 'Fix the tests.')).toBe(' Fix the tests.')
  expect(spacedAt('I checked. ', '', 'Fix the tests.')).toBe('Fix the tests.')
})

test('a dictation in the middle is spaced from the words on either side', () => {
  expect(spacedAt('Look at this', ' and that', 'Fix the tests.')).toBe(' Fix the tests.')
  expect(spacedAt('Look at ', 'that', 'this')).toBe('this ')
})

/** Let the calls in flight settle. */
async function settle() {
  for (let i = 0; i < 20; i += 1) {
    await Promise.resolve()
  }
}

/** Move the clock on by `ms`, a step at a time, and let what that runs
 * settle. */
async function advance(ms: number) {
  for (let left = ms; left > 0; left -= 50) {
    jest.advanceTimersByTime(Math.min(left, 50))
    await settle()
  }
}

/** Super Voice hands the TUI part a dictation for session s1, and the TUI
 * part has had the time to take it. */
async function dictate(tui: Awaited<ReturnType<typeof startTui>>) {
  tui.emit('dictation', { type: 'rpc.super-voice.dictation', data: { id: 'm1', sessionID: 's1' } })
  await advance(100)
}

const placed = (tui: Awaited<ReturnType<typeof startTui>>) => tui.asked.filter(ask => ask.method === 'placed')

test("a dictation after OpenCode's background service restarted goes in the prompt", async () => {
  const tui = await startTui()
  tui.state.dictation = { text: 'dictated words', autosend: false }
  tui.restart()
  await advance(RESUBSCRIBE_MAX_MS)
  await dictate(tui)
  expect(tui.editor.plainText).toBe('keep dictated words this')
  expect(placed(tui).map(ask => ask.input)).toEqual([{ id: 'm1', sessionID: 's1', placed: true }])
  tui.dispose()
})

test('one after the service was down a while goes in the prompt once it is back', async () => {
  const tui = await startTui()
  tui.state.dictation = { text: 'dictated words', autosend: false }
  tui.state.down = true
  tui.restart()
  await advance(5_000)
  expect(tui.streams.size).toBe(0)
  tui.state.down = false
  await advance(RESUBSCRIBE_MAX_MS)
  await dictate(tui)
  expect(tui.editor.plainText).toBe('keep dictated words this')
  tui.dispose()
})

test('after a restart, each event is heard once', async () => {
  const tui = await startTui()
  tui.restart()
  tui.restart()
  await advance(3 * RESUBSCRIBE_MAX_MS)
  expect([...tui.streams].map(stream => stream.name).sort()).toEqual(['dictation', 'replied'])
  tui.dispose()
})

test('closed, the TUI part listens no more, restart or not', async () => {
  const tui = await startTui()
  tui.dispose()
  await advance(100)
  expect(tui.streams.size).toBe(0)
  tui.restart()
  await advance(3 * RESUBSCRIBE_MAX_MS)
  expect(tui.streams.size).toBe(0)
})
