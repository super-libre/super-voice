// SPDX-License-Identifier: GPL-3.0-only
//
// The TUI part's focus claims: when it tells Super Voice the user is in a
// session. And which server part it asks: the one of the session's folder,
// and for a dictation, the one that sent it. OpenCode's TUI modules are
// stood in for: only OpenCode itself gives them to the plugin.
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
 * focus. What it asks the server part, and where, is kept in `asked`. Each
 * session in `folders` works in its folder there; OpenCode knows none for
 * the others. The TUI was started in `/tui`. */
async function startTui() {
  const { default: plugin } = (await import('./tui')) as unknown as {
    default: { setup: (context: unknown) => () => void }
  }
  const asked: Array<{ method: string; input: unknown; options: unknown }> = []
  const state = {
    route: { type: 'session', sessionID: 's1' } as { type: string; sessionID?: string },
    mode: 'base',
    editor: true as boolean,
    folders: { s1: '/sessions/s1' } as Record<string, string>,
  }
  const asks =
    (method: string, answer: unknown = {}) =>
    async (input: unknown, options?: unknown) => {
      asked.push({ method, input, options })
      return answer
    }
  const listeners = new Map<string, (event: unknown) => void>()
  const voice = {
    talk: asks('talk', { noSpeech: true }),
    read: asks('read'),
    stop: asks('stop'),
    status: async () => ({ speaking: false, conversation: false, talk: true }),
    focus: asks('focus'),
    dictation: asks('dictation', { text: 'dictated words' }),
    placed: asks('placed'),
    events: {
      on: (name: string, listener: (event: unknown) => void) => {
        listeners.set(name, listener)
        return () => listeners.delete(name)
      },
    },
  }
  const editor = {
    plainText: 'keep this',
    cursorOffset: 5,
    insertText(text: string) {
      const { plainText, cursorOffset } = editor
      editor.plainText = plainText.slice(0, cursorOffset) + text + plainText.slice(cursorOffset)
    },
  }
  const renderer = Object.defineProperties(new EventEmitter(), {
    keyInput: { value: new EventEmitter() },
    currentFocusedEditor: { get: () => (state.editor ? editor : null) },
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
    data: {
      session: {
        get: (sessionID: string) => {
          const directory = state.folders[sessionID]
          return { id: sessionID, ...(directory ? { location: { directory } } : {}) }
        },
      },
      location: { default: () => ({ directory: '/tui' }) },
    },
  }
  const dispose = plugin.setup(context)
  const key = (name: string, sequence = name) => renderer.keyInput.emit('keypress', { name, sequence })
  const claims = () => asked.filter(ask => ask.method === 'focus').map(ask => ask.input)
  const emit = (name: string, event: unknown) => listeners.get(name)?.(event)
  return { state, renderer, editor, asked, key, claims, emit, dispose }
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

// OpenCode's background service runs a server part for every folder open in
// any TUI. A call that names no folder goes to the one the service was
// started in, the home folder, whose server part knows nothing of the
// session: the first call there was answered 400, and the rest without the
// session's conversation or terms.
test("a call about a session goes to the server part of the session's folder", async () => {
  const tui = await startTui()
  tui.key('a')
  expect(tui.asked).toEqual([
    { method: 'focus', input: { sessionID: 's1' }, options: { location: { directory: '/sessions/s1' } } },
  ])
  tui.dispose()
})

test("a call about a session OpenCode knows no folder for goes to the TUI's", async () => {
  const tui = await startTui()
  tui.state.folders = {}
  tui.key('a')
  expect(tui.asked).toEqual([
    { method: 'focus', input: { sessionID: 's1' }, options: { location: { directory: '/tui' } } },
  ])
  tui.dispose()
})

// A dictation is held by the server part that sent its event, which may not
// be the one of the session's folder: one asked elsewhere answered 400 or
// nothing, and left the dictation to be typed.
test('a dictation is taken from, and said placed to, the server part that sent it', async () => {
  const tui = await startTui()
  tui.emit('dictation', {
    type: 'rpc.super-voice.dictation',
    location: { directory: '/sent' },
    data: { id: 'm1', sessionID: 's1' },
  })
  await new Promise(resolve => setTimeout(resolve, 0))
  const at = { location: { directory: '/sent' } }
  expect(tui.asked).toEqual([
    { method: 'dictation', input: { id: 'm1' }, options: at },
    { method: 'placed', input: { id: 'm1', sessionID: 's1', placed: true }, options: at },
  ])
  expect(tui.editor.plainText).toBe('keep dictated words this')
  tui.dispose()
})

test("a dictation event that names no folder is taken from its session's", async () => {
  const tui = await startTui()
  tui.emit('dictation', { type: 'rpc.super-voice.dictation', data: { id: 'm1', sessionID: 's1' } })
  await new Promise(resolve => setTimeout(resolve, 0))
  expect(tui.asked[0]).toEqual({
    method: 'dictation',
    input: { id: 'm1' },
    options: { location: { directory: '/sessions/s1' } },
  })
  tui.dispose()
})
