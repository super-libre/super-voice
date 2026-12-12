// SPDX-License-Identifier: GPL-3.0-only
//
// The TUI part sends a dictated prompt by itself: after a countdown in the
// row above the prompt, which a key or a change to the prompt stops, and only
// while the user lets it. OpenCode's TUI modules are stood in for
// (`tui.stand-in.ts`), and so are the clock and its timers.
import { afterEach, beforeEach, expect, jest, test } from 'bun:test'

import { COUNTDOWN_TICK_MS, DRAFT_SETTLE_MS, SEND_AFTER_MS } from './autosend'
import { startTui } from './tui.stand-in'

beforeEach(() => jest.useFakeTimers())
afterEach(() => jest.useRealTimers())

/** Let the calls in flight settle. */
async function settle() {
  for (let i = 0; i < 20; i += 1) {
    await Promise.resolve()
  }
}

/** Move the clock on by `ms`, and let what that runs settle. */
async function advance(ms: number) {
  for (let left = ms; left > 0; left -= COUNTDOWN_TICK_MS) {
    jest.advanceTimersByTime(Math.min(left, COUNTDOWN_TICK_MS))
    await settle()
  }
}

/** The TUI part, once its first look at Super Voice's status is done. */
async function started() {
  const tui = await startTui()
  await advance(1)
  return tui
}

/** Super Voice hands the TUI part a dictation for session s1. */
async function dictate(tui: Awaited<ReturnType<typeof startTui>>) {
  tui.emit('dictation', { type: 'rpc.super-voice.dictation', data: { id: 'm1', sessionID: 's1' } })
  await settle()
}

const drafts = (tui: Awaited<ReturnType<typeof startTui>>) => tui.asked.filter(ask => ask.method === 'draft')
const countdown = (seconds: number) => `Sending in ${seconds} s. Press Enter to send now, or edit to stop.`

test('a dictation put in the prompt counts down, then the whole prompt is sent as Enter sends it', async () => {
  const tui = await started()
  await dictate(tui)
  // Super Voice is asked about the prompt as it stands, at the session's
  // folder, after it is told the words are in.
  expect(tui.asked.map(ask => ask.method)).toEqual(['dictation', 'placed', 'draft'])
  expect(drafts(tui)[0]).toEqual({
    method: 'draft',
    input: { sessionID: 's1', text: 'keep dictated words this' },
    options: { location: { directory: '/sessions/s1' } },
  })
  expect(tui.row()).toBe(countdown(5))
  await advance(2_500)
  expect(tui.row()).toBe(countdown(3))
  expect(tui.sent).toEqual([])
  await advance(SEND_AFTER_MS - 2_500)
  expect(tui.sent).toEqual(['keep dictated words this'])
  expect(tui.editor.plainText).toBe('')
  expect(tui.row()).toBe('0: Talk')
  tui.dispose()
})

test('a key stops the countdown, and the words wait for Enter', async () => {
  const tui = await started()
  await dictate(tui)
  expect(tui.row()).toBe(countdown(5))
  // The dictation is used up by now.
  tui.state.drafted = { dictated: false }
  await advance(1_000)
  // A key that changes nothing, which OpenCode takes before the plugin's
  // turn would come.
  tui.key('escape')
  expect(tui.row()).toBe('0: Talk')
  await advance(SEND_AFTER_MS * 2)
  expect(tui.sent).toEqual([])
  expect(tui.editor.plainText).toBe('keep dictated words this')
  tui.dispose()
})

test('a change to the prompt, or a move of its cursor, stops the countdown', async () => {
  for (const change of [
    (editor: { plainText: string }) => (editor.plainText += '!'),
    (editor: { cursorOffset: number }) => (editor.cursorOffset = 0),
  ]) {
    const tui = await started()
    await dictate(tui)
    change(tui.editor)
    await advance(COUNTDOWN_TICK_MS)
    expect(tui.row()).toBe('0: Talk')
    await advance(SEND_AFTER_MS)
    expect(tui.sent).toEqual([])
    tui.dispose()
  }
})

test('leaving the prompt, for a dialog or another session, stops the countdown', async () => {
  for (const leave of [
    (state: { mode: string }) => (state.mode = 'modal'),
    (state: { route: { type: string; sessionID?: string } }) => (state.route = { type: 'session', sessionID: 's2' }),
  ]) {
    const tui = await started()
    await dictate(tui)
    leave(tui.state)
    await advance(SEND_AFTER_MS)
    expect(tui.sent).toEqual([])
    tui.dispose()
  }
})

test('with sending by itself off, a dictation waits in the prompt with no countdown', async () => {
  const tui = await started()
  tui.state.dictation = { text: 'dictated words', autosend: false }
  await dictate(tui)
  expect(drafts(tui)).toEqual([])
  expect(tui.row()).toBe('0: Talk')
  await advance(SEND_AFTER_MS * 2)
  expect(tui.sent).toEqual([])
  expect(tui.editor.plainText).toBe('keep dictated words this')
  tui.dispose()
})

test('a prompt that does not hold the dictation is not sent', async () => {
  const tui = await started()
  tui.state.drafted = { dictated: false }
  await dictate(tui)
  expect(drafts(tui).length).toBe(1)
  expect(tui.row()).toBe('0: Talk')
  await advance(SEND_AFTER_MS * 2)
  expect(tui.sent).toEqual([])
  tui.dispose()
})

test('a dictation Super Voice typed into the prompt counts down once its keys stop', async () => {
  const tui = await started()
  tui.editor.setText('Run the tests.')
  for (const key of ['R', 'u', 'n']) {
    tui.key(key)
    await advance(100)
  }
  expect(drafts(tui)).toEqual([])
  await advance(DRAFT_SETTLE_MS)
  expect(drafts(tui).map(ask => ask.input)).toEqual([{ sessionID: 's1', text: 'Run the tests.' }])
  expect(tui.row()).toBe(countdown(5))
  await advance(SEND_AFTER_MS)
  expect(tui.sent).toEqual(['Run the tests.'])
  tui.dispose()
})

test('with sending by itself off, a typed prompt is not checked for a dictation', async () => {
  const tui = await started()
  tui.state.autosend = false
  // The status the TUI part asks for now and then says so.
  await advance(5_000)
  tui.editor.setText('Run the tests.')
  tui.key('n')
  await advance(DRAFT_SETTLE_MS * 2)
  expect(drafts(tui)).toEqual([])
  expect(tui.row()).toBe('0: Talk')
  tui.dispose()
})

test('a dictation that asked Super Voice itself, as "say that again" does, is cleared from the prompt', async () => {
  const tui = await started()
  tui.editor.setText('')
  tui.state.drafted = { dictated: true, answered: 'Reading the last reply again.' }
  await dictate(tui)
  expect(tui.editor.plainText).toBe('')
  expect(tui.row()).toBe('0: Talk')
  await advance(SEND_AFTER_MS)
  expect(tui.sent).toEqual([])
  tui.dispose()
})

test('the countdown shows with Talk turned off too', async () => {
  const tui = await started()
  tui.state.talk = false
  await advance(5_000)
  expect(tui.row()).toBeUndefined()
  await dictate(tui)
  expect(tui.row()).toBe(countdown(5))
  await advance(SEND_AFTER_MS)
  expect(tui.sent).toEqual(['keep dictated words this'])
  expect(tui.row()).toBeUndefined()
  tui.dispose()
})
