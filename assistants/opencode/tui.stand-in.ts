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
 * prompt the editor sent, as OpenCode's Enter sends it. `restart` ends the
 * event streams, as OpenCode's background service restarting does, and
 * while `down` none opens. */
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
    down: false,
  }
  const asks =
    (method: string, answer: () => unknown = () => ({})) =>
    async (input: unknown, options?: unknown) => {
      asked.push({ method, input, options })
      return answer()
    }
  /** The event streams open, as OpenCode's TUI hears the server part's
   * events over one from its background service. */
  const streams = new Set<{ name: string; push: (event: unknown) => void; end: () => void }>()
  /** An event stream, as OpenCode's TUI gives a plugin one: it ends when the
   * service restarts, and fails to open while the service is down. */
  const subscribe = (name: string, options?: { signal?: AbortSignal }): AsyncIterable<unknown> => ({
    [Symbol.asyncIterator]() {
      const queued: unknown[] = []
      let ended = false
      let wake: (() => void) | undefined
      const stream = {
        name,
        push(event: unknown) {
          queued.push(event)
          wake?.()
        },
        end() {
          ended = true
          wake?.()
        },
      }
      let opened = false
      return {
        async next() {
          if (!opened) {
            opened = true
            if (state.down) {
              throw new Error('The service is down.')
            }
            streams.add(stream)
            options?.signal?.addEventListener('abort', stream.end, { once: true })
          }
          while (queued.length === 0 && !ended) {
            await new Promise<void>(resolve => (wake = resolve))
          }
          if (queued.length > 0) {
            return { done: false, value: queued.shift() }
          }
          streams.delete(stream)
          return { done: true, value: undefined }
        },
        async return() {
          stream.end()
          streams.delete(stream)
          return { done: true, value: undefined }
        },
      }
    },
  })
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
      subscribe,
      // As OpenCode's: it hears one stream, and stops when that ends.
      on: (name: string, listener: (event: unknown) => void) => {
        const controller = new AbortController()
        void (async () => {
          for await (const event of subscribe(name, { signal: controller.signal })) {
            listener(event)
          }
        })().catch(() => {})
        return () => controller.abort()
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
  /** The server part sends an event: it reaches each stream open for it. */
  const emit = (name: string, event: unknown) => {
    for (const stream of streams) {
      if (stream.name === name) {
        stream.push(event)
      }
    }
  }
  /** OpenCode's background service restarts: every event stream ends. */
  const restart = () => {
    for (const stream of streams) {
      stream.end()
    }
  }
  /** What the row above the prompt says, or nothing when it is hidden. */
  const row = () => {
    const shown = renderRow()
    return shown.props.when ? (shown.props.children as Element).props.children : undefined
  }
  return { state, renderer, editor, asked, sent, toasts, key, claims, emit, restart, streams, row, dispose }
}
