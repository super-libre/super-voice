// SPDX-License-Identifier: GPL-3.0-only
//
// The TUI part, set up for its tests with a stand-in for OpenCode's context:
// only OpenCode itself gives the plugin its TUI modules. Not part of the
// plugin.
import { EventEmitter } from 'node:events'

import { mock } from 'bun:test'

/** OpenTUI's key input: each listener in turn, until one stops the key. */
class KeyInput extends EventEmitter {
  override emit(name: string, event?: { propagationStopped?: boolean }): boolean {
    for (const listener of this.listeners(name)) {
      listener(event)
      if (event?.propagationStopped) {
        break
      }
    }
    return true
  }
}

/** The keys OpenCode's own handlers take, and stop: no listener after them
 * sees one. */
const TAKEN_KEYS: ReadonlySet<string> = new Set(['return', 'backspace', 'left', 'right', 'up', 'down', 'escape'])

/** An element as the stand-in JSX makes it. */
type Element = { type: unknown; props: { when?: unknown; children?: unknown } }

mock.module('@opencode/plugin/tui', () => ({ Plugin: { define: (plugin: unknown) => plugin } }))
mock.module('@opencode/plugin/rpc', () => ({ Rpc: { define: (rpc: unknown) => rpc } }))
mock.module('solid-js', () => ({
  Show: () => null,
  createSignal: <T>(value: T) => {
    let current = value
    return [() => current, (next: T) => (current = next)]
  },
}))
const element = (type: unknown, props: Element['props']): Element => ({ type, props })
mock.module('react/jsx-dev-runtime', () => ({ jsxDEV: element, Fragment: 'fragment' }))
mock.module('react/jsx-runtime', () => ({ jsx: element, jsxs: element, Fragment: 'fragment' }))

/** The TUI part, set up with a stand-in for OpenCode's context: `route` is
 * the screen shown, `mode` the keymap's, `editor` whether an editor has the
 * focus, `talk` whether the user shows Talk, `autosend` whether Super Voice says a dictated prompt sends by
 * itself, `speaking` whether the session's speech plays, and `replied` when
 * its last reply began to be read aloud. What it asks the server part, and
 * where, is kept in `asked`, and `drafted` is what Super Voice answers a
 * draft. Each session in `folders` works in its folder there; OpenCode knows
 * none for the others. The TUI was started in `/tui`. `sent` holds each
 * prompt the editor sent, as OpenCode's Enter sends it. */
export async function startTui() {
  const { default: plugin } = (await import('./tui')) as unknown as {
    default: { setup: (context: unknown) => () => void }
  }
  const asked: Array<{ method: string; input: unknown; options: unknown }> = []
  const state = {
    route: { type: 'session', sessionID: 's1' } as { type: string; sessionID?: string },
    mode: 'base',
    editor: true as boolean,
    talk: true,
    autosend: true as boolean | undefined,
    speaking: false,
    replied: undefined as number | undefined,
    dictation: { text: 'dictated words', autosend: true } as Record<string, unknown>,
    drafted: { dictated: true } as Record<string, unknown>,
    folders: { s1: '/sessions/s1' } as Record<string, string>,
  }
  const asks =
    (method: string, answer: () => unknown = () => ({})) =>
    async (input: unknown, options?: unknown) => {
      asked.push({ method, input, options })
      return answer()
    }
  const listeners = new Map<string, (event: unknown) => void>()
  const voice = {
    talk: asks('talk', () => ({ noSpeech: true })),
    read: asks('read'),
    stop: asks('stop'),
    status: async () => ({
      speaking: state.speaking,
      conversation: false,
      talk: state.talk,
      ...(state.autosend === undefined ? {} : { autosend: state.autosend }),
      ...(state.replied === undefined ? {} : { replied: state.replied }),
    }),
    focus: asks('focus'),
    dictation: asks('dictation', () => state.dictation),
    draft: asks('draft', () => state.drafted),
    placed: asks('placed'),
    events: {
      on: (name: string, listener: (event: unknown) => void) => {
        listeners.set(name, listener)
        return () => listeners.delete(name)
      },
    },
  }
  const sent: string[] = []
  const editor = {
    plainText: 'keep this',
    cursorOffset: 5,
    insertText(text: string) {
      const { plainText, cursorOffset } = editor
      editor.plainText = plainText.slice(0, cursorOffset) + text + plainText.slice(cursorOffset)
      editor.cursorOffset += text.length
    },
    setText(text: string) {
      editor.plainText = text
      editor.cursorOffset = text.length
    },
    submit() {
      sent.push(editor.plainText)
      editor.setText('')
      return true
    },
  }
  const keyInput = new KeyInput()
  keyInput.on('keypress', (key: { name: string; propagationStopped?: boolean }) => {
    if (TAKEN_KEYS.has(key.name)) {
      key.propagationStopped = true
    }
  })
  const renderer = Object.defineProperties(new EventEmitter(), {
    keyInput: { value: keyInput },
    currentFocusedEditor: { get: () => (state.editor ? editor : null) },
  }) as EventEmitter & { keyInput: EventEmitter }
  const toasts: string[] = []
  let renderRow: () => Element = () => element('none', {})
  const context = {
    client: { rpc: () => voice, session: { prompt: async () => ({}) } },
    renderer,
    keymap: { layer: () => {}, mode: { current: () => state.mode } },
    ui: {
      router: { current: () => state.route },
      slot: ({ render }: { render: () => Element }) => {
        renderRow = render
        return () => {}
      },
      toast: { show: ({ message }: { message: string }) => toasts.push(message) },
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
  /** What the row above the prompt says, or nothing when it is hidden. */
  const row = () => {
    const shown = renderRow()
    return shown.props.when ? (shown.props.children as Element).props.children : undefined
  }
  return { state, renderer, editor, asked, sent, toasts, key, claims, emit, row, dispose }
}
