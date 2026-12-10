// SPDX-License-Identifier: GPL-3.0-only
//
// The TUI part's focus claims: when it tells Super Voice the user is in a
// session. OpenCode's TUI modules are stood in for: only OpenCode itself
// gives them to the plugin.
import { EventEmitter } from 'node:events'

import { afterEach, beforeEach, expect, mock, setSystemTime, test } from 'bun:test'

import { FOCUS_EVERY_MS, FocusClaims, isSpace } from './focus'

mock.module('@opencode/plugin/tui', () => ({ Plugin: { define: (plugin: unknown) => plugin } }))
mock.module('@opencode/plugin/rpc', () => ({ Rpc: { define: (rpc: unknown) => rpc } }))
mock.module('solid-js', () => ({
  Show: () => null,
  createSignal: <T,>(value: T) => {
    let current = value
    return [() => current, (next: T) => (current = next)]
  },
}))
mock.module('react/jsx-dev-runtime', () => ({ jsxDEV: () => null, Fragment: 'fragment' }))
mock.module('react/jsx-runtime', () => ({ jsx: () => null, jsxs: () => null, Fragment: 'fragment' }))

test('a key tells Super Voice once a second at most, a space at once', () => {
  const claims = new FocusClaims()
  expect(claims.due('s1', 10_000, false)).toBe(true)
  expect(claims.due('s1', 10_500, false)).toBe(false)
  expect(claims.due('s1', 10_000 + FOCUS_EVERY_MS, false)).toBe(true)
  // The user typed a moment ago, then started a dictation, which typed a
  // space to find the session: the space is told at once.
  expect(claims.due('s1', 11_300, true)).toBe(true)
  // A letter after it waits out the second, as before.
  expect(claims.due('s1', 11_600, false)).toBe(false)
  expect(claims.due('s1', 12_300, false)).toBe(true)
})

test('a key in another session tells Super Voice at once', () => {
  const claims = new FocusClaims()
  expect(claims.due('s1', 10_000, false)).toBe(true)
  expect(claims.due('s2', 10_100, false)).toBe(true)
  expect(claims.due('s2', 10_200, false)).toBe(false)
  expect(claims.due('s1', 10_300, false)).toBe(true)
})

test('a space is a space typed, not a shortcut with one', () => {
  expect(isSpace({ name: 'space', sequence: ' ' })).toBe(true)
  expect(isSpace({ name: ' ', sequence: ' ' })).toBe(true)
  expect(isSpace({ name: 'a', sequence: 'a' })).toBe(false)
  expect(isSpace({ name: 'space', sequence: '\x00', ctrl: true })).toBe(false)
  expect(isSpace({ name: 'space', sequence: '\x1b ', meta: true })).toBe(false)
})

/** The TUI part, set up with a stand-in for OpenCode's context: `route` is
 * the screen shown, `mode` the keymap's, `editor` whether an editor has the
 * focus. What it asks the server part is kept in `asked`. */
async function startTui() {
  const { default: plugin } = (await import('./tui')) as unknown as {
    default: { setup: (context: unknown) => () => void }
  }
  const asked: Array<{ method: string; input: unknown }> = []
  const state = {
    route: { type: 'session', sessionID: 's1' } as { type: string; sessionID?: string },
    mode: 'base',
    editor: true as boolean,
  }
  const asks =
    (method: string, answer: unknown = {}) =>
    async (input: unknown) => {
      asked.push({ method, input })
      return answer
    }
  const voice = {
    talk: asks('talk', { noSpeech: true }),
    read: asks('read'),
    stop: asks('stop'),
    status: async () => ({ speaking: false, conversation: false, talk: true }),
    focus: asks('focus'),
    events: { on: () => () => {} },
  }
  const renderer = Object.defineProperties(new EventEmitter(), {
    keyInput: { value: new EventEmitter() },
    currentFocusedEditor: { get: () => (state.editor ? { plainText: '' } : null) },
  }) as EventEmitter & { keyInput: EventEmitter }
  const context = {
    client: { rpc: () => voice, session: { prompt: async () => ({}) } },
    renderer,
    keymap: { layer: () => {}, mode: { current: () => state.mode } },
    ui: {
      router: { current: () => state.route },
      slot: () => () => {},
      toast: { show: () => {} },
    },
    theme: { text: { muted: 'grey' } },
  }
  const dispose = plugin.setup(context)
  const key = (name: string, sequence = name) => renderer.keyInput.emit('keypress', { name, sequence })
  const claims = () => asked.filter(ask => ask.method === 'focus').map(ask => ask.input)
  return { state, renderer, key, claims, dispose }
}

let now = 1_000_000
const advance = (ms: number) => setSystemTime(new Date((now += ms)))
beforeEach(() => advance(0))
afterEach(() => setSystemTime())

test("a key in a session's prompt tells Super Voice the user is in it, once a second at most", async () => {
  const tui = await startTui()
  tui.key('a')
  tui.key('b')
  expect(tui.claims()).toEqual([{ sessionID: 's1' }])
  advance(FOCUS_EVERY_MS)
  tui.key('c')
  expect(tui.claims().length).toBe(2)
  // The space a dictation types to find the session is told at once.
  advance(300)
  tui.key('space', ' ')
  expect(tui.claims().length).toBe(3)
  tui.dispose()
})

test('a key outside a session, or outside its prompt, tells Super Voice nothing', async () => {
  const tui = await startTui()
  tui.state.route = { type: 'home' }
  tui.key('a')
  tui.key('space', ' ')
  expect(tui.claims()).toEqual([])

  // A dialog, like the session list, has the keys.
  tui.state.route = { type: 'session', sessionID: 's1' }
  tui.state.mode = 'modal'
  tui.key('space', ' ')
  // No editor has the focus.
  tui.state.mode = 'base'
  tui.state.editor = false
  tui.key('space', ' ')
  expect(tui.claims()).toEqual([])

  // The completion list shows while the user types in the prompt.
  tui.state.editor = true
  tui.state.mode = 'autocomplete'
  tui.key('a')
  expect(tui.claims()).toEqual([{ sessionID: 's1' }])
  tui.dispose()
})

test("coming back to OpenCode's terminal on a session tells Super Voice at once", async () => {
  const tui = await startTui()
  tui.key('a')
  advance(200)
  tui.renderer.emit('focus')
  expect(tui.claims()).toEqual([{ sessionID: 's1' }, { sessionID: 's1' }])
  tui.state.route = { type: 'home' }
  tui.renderer.emit('focus')
  expect(tui.claims().length).toBe(2)
  tui.dispose()
})

test('once the TUI part is gone, a key tells Super Voice nothing', async () => {
  const tui = await startTui()
  tui.dispose()
  tui.key('a')
  tui.renderer.emit('focus')
  expect(tui.claims()).toEqual([])
})
