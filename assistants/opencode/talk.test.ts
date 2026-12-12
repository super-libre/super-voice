// SPDX-License-Identifier: GPL-3.0-only
//
// The TUI part opens the microphone once a spoken prompt's reply has been
// read aloud: when the `replied` event says the reply is read, or when
// `status` says so, for a TUI that missed the event, as one sent while
// OpenCode's background service restarted under it. OpenCode's TUI
// modules are stood in for (`tui.stand-in.ts`), and so are the clock and its
// timers.
import { afterEach, beforeEach, expect, jest, test } from 'bun:test'

import { RESUBSCRIBE_MAX_MS } from './events'
import { startTui } from './tui.stand-in'

beforeEach(() => jest.useFakeTimers())
afterEach(() => jest.useRealTimers())

/** How often the row asks Super Voice what the session's speech does while
 * nothing goes on, and while something does. */
const QUIET_POLL_MS = 5000
const POLL_MS = 1000

/** Let the calls in flight settle. */
async function settle() {
  for (let i = 0; i < 20; i += 1) {
    await Promise.resolve()
  }
}

/** Move the clock on by `ms`, a step at a time, and let what that runs
 * settle. */
async function advance(ms: number) {
  for (let left = ms; left > 0; left -= 100) {
    jest.advanceTimersByTime(Math.min(left, 100))
    await settle()
  }
}

/** The TUI part on session s1 with an empty prompt, once its first look at
 * Super Voice's status is done. */
async function started() {
  const tui = await startTui()
  tui.editor.setText('')
  await advance(1)
  return tui
}

const talks = (tui: Awaited<ReturnType<typeof startTui>>) => tui.asked.filter(ask => ask.method === 'talk')

test('with no replied event, a reply status says was read opens the microphone once it has been', async () => {
  const tui = await started()
  tui.state.replied = Date.now()
  tui.state.speaking = true
  await advance(QUIET_POLL_MS)
  expect(talks(tui)).toEqual([])

  tui.state.speaking = false
  await advance(POLL_MS)
  expect(talks(tui)).toHaveLength(1)
  expect(talks(tui)[0].input).toEqual({ sessionID: 's1' })

  // The same reply, looked at again, opens it no more.
  await advance(3 * QUIET_POLL_MS)
  expect(talks(tui)).toHaveLength(1)
  tui.dispose()
})

test('a reply both the event and status tell of opens the microphone once', async () => {
  const tui = await started()
  tui.state.replied = Date.now()
  tui.state.speaking = true
  tui.emit('replied', { type: 'rpc.super-voice.replied', data: { sessionID: 's1' } })
  await advance(POLL_MS)
  tui.state.speaking = false
  await advance(3 * QUIET_POLL_MS)
  expect(talks(tui)).toHaveLength(1)
  tui.dispose()
})

test('a reply read a while before the TUI part looked does not open the microphone', async () => {
  const tui = await startTui()
  tui.editor.setText('')
  tui.state.replied = Date.now() - 60_000
  await advance(3 * QUIET_POLL_MS)
  expect(talks(tui)).toEqual([])
  tui.dispose()
})

test('typing while the reply is read keeps the microphone closed', async () => {
  const tui = await started()
  tui.state.replied = Date.now()
  tui.state.speaking = true
  await advance(QUIET_POLL_MS)
  tui.editor.setText('wait')
  await advance(POLL_MS)
  tui.state.speaking = false
  await advance(3 * QUIET_POLL_MS)
  expect(talks(tui)).toEqual([])
  tui.dispose()
})

test('with no replied event, a reply that was read before the first look opens the microphone at once', async () => {
  const tui = await started()
  tui.state.replied = Date.now()
  await advance(QUIET_POLL_MS)
  expect(talks(tui)).toHaveLength(1)
  tui.dispose()
})

test("after OpenCode's background service restarted, the replied event alone opens the microphone", async () => {
  const tui = await started()
  tui.restart()
  await advance(RESUBSCRIBE_MAX_MS)
  // Status tells of no reply: only the event does.
  tui.state.speaking = true
  tui.emit('replied', { type: 'rpc.super-voice.replied', data: { sessionID: 's1' } })
  await advance(POLL_MS)
  tui.state.speaking = false
  await advance(POLL_MS)
  expect(talks(tui)).toHaveLength(1)
  tui.dispose()
})
