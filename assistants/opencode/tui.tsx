// SPDX-License-Identifier: GPL-3.0-only
//
// Super Voice's OpenCode plugin, the TUI part: one row above the prompt and
// one key, 0, while the prompt is empty; in a prompt with text, 0 is typed.
// 0 is Talk: it records the user and sends what they said as a spoken
// prompt. While Super Voice speaks, 0 stops it, and in a spoken conversation
// starts Talk. While Talk records, 0 ends the recording, which is still sent. Once a spoken prompt's reply has been
// read aloud, Talk starts again by itself, unless the user has typed.
//
// With Talk turned off on Super Voice's Assistants page, there is no row and
// no key: 0 types a 0, and Talk never starts by itself.
//
// OpenCode has no place under a reply for a button, so /read reads a reply
// aloud again instead, Talk shown or not.
//
// A key in a session's prompt, and OpenCode's terminal coming back into
// focus on a session, tell Super Voice the user is in that session, so a
// dictation they start with Super Voice's shortcut is heard with its context,
// and only that session sends it as spoken. Its words come to this part,
// which puts them in that session's prompt at the cursor, wherever the user
// clicked since. Unless the user turned that off on the Assistants page, the
// row then counts down, and the prompt is sent as spoken, as OpenCode's Enter
// sends it, unless the user presses a key or changes the prompt first. Off,
// the words wait for their Enter. So does a dictation Super Voice typed into
// the prompt, once its keys stop.
//
// OpenCode runs a server part for each folder it has open, often in one
// background service for every TUI, so each call names the folder of the
// session it is about, and a dictation is taken from the folder that sent
// it: a call that names none goes to the folder the service was started in,
// whose server part knows nothing of this session.

import { Plugin } from '@opencode/plugin/tui'
import { Show, createSignal } from 'solid-js'

import { Autosend, type Prompt } from './autosend'
import { spacedAt } from './dictation'
import { keepListening } from './events'
import { FocusClaims, type Key, isSpace } from './focus'
import { type Dictation, type Drafted, type Heard, type Outcome, type Status, Voice } from './rpc'

/** How often the row asks Super Voice what this session's speech is doing
 * while something goes on: speech, Talk, a spoken conversation, or a reply
 * about to be read. */
const POLL_MS = 1000
/** How often it asks otherwise, for speech started elsewhere and for the
 * Talk switch: seldom enough that a few OpenCode windows left open stay well
 * within what Super Voice lets one key ask. */
const QUIET_POLL_MS = 5000
/** How long to wait for a reply's reading to start before giving up on it. */
const START_WAIT_MS = 10_000
/** The keymap modes in which a key goes to the prompt: OpenCode's own, and
 * its completion list's, which shows while the user types `/` or `@`. A
 * dialog, a menu or a form has a mode of its own. */
const PROMPT_MODES: ReadonlySet<string> = new Set(['base', 'autocomplete'])
/** What `/read` takes. */
const READ_USAGE = '/read reads the last reply aloud; /read 1 the one before it, up to 9. /read again stops it.'

type Phase = 'idle' | 'listening' | 'sending'
/** Where OpenCode runs a call: the server part of a folder. */
type Location = { directory?: string }

export default Plugin.define({
  id: 'super-voice.tui',
  setup(context) {
    const voice = context.client.rpc(Voice)
    const [phase, setPhase] = createSignal<Phase>('idle')
    const [speaking, setSpeaking] = createSignal(false)
    const [conversation, setConversation] = createSignal(false)
    /** Whether the user shows Talk, as Super Voice last said. */
    const [shown, setShown] = createSignal(true)
    /** Whether the user lets a prompt dictated into a session send by
     * itself, as Super Voice last said. */
    let autosends = true
    /** The seconds left before a dictated prompt is sent, while it counts
     * down. */
    const [secondsLeft, setSecondsLeft] = createSignal<number | undefined>()
    /** The session whose reply is being read, to listen once it has been. */
    let armed: { sessionID: string; since: number; heard: boolean } | undefined
    /** When each session's last reply read aloud began, as `status` last
     * said: one it says that differs is a new reply. */
    const seenReplies = new Map<string, number>()

    const currentSession = (): string | undefined => {
      const route = context.ui.router.current() as { type?: string; sessionID?: string }
      return route.type === 'session' ? route.sessionID : undefined
    }
    const promptIsEmpty = () => !(context.renderer.currentFocusedEditor?.plainText ?? '').trim()
    /** A call to the server part of `location`'s folder, or of the folder
     * this TUI was started in when it names none. */
    const callAt = (location?: Location): { location?: { directory: string } } => {
      const directory = location?.directory ?? (context.data.location.default() as Location | undefined)?.directory
      return directory ? { location: { directory } } : {}
    }
    /** The folder `sessionID` works in, as OpenCode knows it. */
    const folderOf = (sessionID: string) =>
      (context.data.session.get(sessionID) as { location?: Location } | undefined)?.location
    /** A call about `sessionID`, to the server part of its folder. */
    const about = (sessionID: string) => callAt(folderOf(sessionID))

    // Sending a dictated prompt by itself, after a countdown.
    /** The editor a session's prompt is in, while it has the keys. */
    const promptEditor = () => {
      const editor = context.renderer.currentFocusedEditor
      return currentSession() && editor && isInPrompt() ? editor : undefined
    }
    const autosend = new Autosend({
      prompt: (): Prompt | undefined => {
        const sessionID = currentSession()
        const editor = promptEditor()
        return sessionID && editor ? { sessionID, text: editor.plainText, cursor: editor.cursorOffset } : undefined
      },
      autosends: () => autosends,
      isFree: () => phase() === 'idle',
      draft: async ({ sessionID, text }) =>
        (await voice.draft({ sessionID, text }, about(sessionID))) as Drafted,
      // The prompt's own submit is what OpenCode's Enter runs: it sends the
      // whole prompt as it stands, and empties it.
      submit: () => {
        const editor = promptEditor() as { submit?: () => boolean } | undefined
        if (typeof editor?.submit === 'function') {
          editor.submit()
        } else {
          context.ui.toast.show({ message: 'Press Enter to send what you said.', variant: 'info' })
        }
      },
      clear: () => promptEditor()?.setText(''),
      show: setSecondsLeft,
    })

    // Telling Super Voice the user is in the session they type in.
    const claims = new FocusClaims()
    const claimFocus = (atOnce: boolean) => {
      const sessionID = currentSession()
      if (sessionID && claims.due(sessionID, Date.now(), atOnce)) {
        void voice.focus({ sessionID }, about(sessionID)).catch(() => {})
      }
    }
    const isInPrompt = () =>
      context.renderer.currentFocusedEditor != null && PROMPT_MODES.has(context.keymap.mode.current())
    const onKey = (key: Key) => {
      const inPrompt = isInPrompt()
      if (inPrompt) {
        claimFocus(isSpace(key))
      }
      autosend.pressed(inPrompt && currentSession() !== undefined)
    }
    const onPaste = () => {
      const inPrompt = isInPrompt()
      if (inPrompt) {
        claimFocus(false)
      }
      autosend.pressed(inPrompt && currentSession() !== undefined)
    }
    // The user came back to this terminal: what they dictate next is likely
    // for the session it shows.
    const onTerminalFocus = () => claimFocus(true)
    // Ahead of OpenCode's own handlers, which stop the keys they take, as
    // Enter, Backspace and the arrows: each key is seen, and none stopped.
    context.renderer.keyInput.prependListener('keypress', onKey)
    context.renderer.keyInput.prependListener('paste', onPaste)
    context.renderer.on('focus', onTerminalFocus)

    const talk = async (sessionID: string) => {
      if (phase() !== 'idle') {
        return
      }
      armed = undefined
      setPhase('listening')
      const heard = await voice
        .talk({ sessionID }, about(sessionID))
        .catch(() => ({ error: 'Super Voice is not reachable.' }))
      const { text, noSpeech, error } = heard as Heard
      const words = (text ?? '').trim()
      if (error || noSpeech || !words) {
        setPhase('idle')
        context.ui.toast.show({ message: error || 'No speech heard.', variant: error ? 'error' : 'info' })
        return
      }
      setPhase('sending')
      await context.client.session
        .prompt({ sessionID, text: words, metadata: { superVoice: { spoken: true } } })
        .catch(() => context.ui.toast.show({ message: 'Could not send what you said.', variant: 'error' }))
      setPhase('idle')
    }

    const press = () => {
      const sessionID = currentSession()
      // A 0 typed into a prompt is the user's, whatever plays or records.
      if (!sessionID || !shown() || !promptIsEmpty()) {
        return false
      }
      if (phase() === 'listening') {
        void voice.stop({ sessionID }, about(sessionID))
        return
      }
      if (speaking()) {
        armed = undefined
        void voice.stop({ sessionID }, about(sessionID)).then(() => {
          if (conversation()) {
            void talk(sessionID)
          }
        })
        return
      }
      if (phase() !== 'idle') {
        return false
      }
      void talk(sessionID)
    }

    /** `/read` and `/read 3`: read the last reply aloud again, or the one
     * that many back. Plain `/read` stops what this session says. */
    const readAgain = async (input?: string) => {
      const sessionID = currentSession()
      if (!sessionID) {
        return
      }
      const given = (input ?? '').trim()
      if (!given && speaking()) {
        setSpeaking(false)
        await voice.stop({ sessionID }, about(sessionID)).catch(() => {})
        return
      }
      if (given && !/^[0-9]$/.test(given)) {
        context.ui.toast.show({ message: READ_USAGE, variant: 'info' })
        return
      }
      // Hearing a reply again is not a turn to answer.
      armed = undefined
      const answer = await voice
        .read({ sessionID, back: Number(given || '0') }, about(sessionID))
        .catch(() => ({ error: 'Super Voice is not reachable.' }))
      const { error } = answer as Outcome
      if (error) {
        context.ui.toast.show({ message: error, variant: 'error' })
      } else {
        setSpeaking(true)
        pollIn(POLL_MS)
      }
    }

    context.keymap.layer(() => ({
      commands: [{ id: 'super-voice.talk', title: 'Talk', bind: '0', run: press }],
    }))
    // Slash commands and the command palette offer only what every mode
    // reaches, as OpenCode's own /btw is.
    context.keymap.layer(() => ({
      mode: 'global',
      commands: [
        {
          id: 'super-voice.read',
          title: 'Read a reply aloud',
          description: READ_USAGE,
          group: 'Super Voice',
          palette: true,
          slash: { name: 'read', arguments: true },
          run: readAgain,
        },
      ],
    }))

    const label = () => {
      const left = secondsLeft()
      if (left !== undefined) {
        return `Sending in ${left} s. Press Enter to send now, or edit to stop.`
      }
      if (phase() === 'listening') {
        return 'Listening. 0: Stop listening'
      }
      if (phase() === 'sending') {
        return 'Sending what you said.'
      }
      if (speaking()) {
        return conversation() ? '0: Stop and talk' : '0: Stop speaking'
      }
      return '0: Talk'
    }

    // A dictated prompt's countdown shows with Talk turned off too, as it
    // sends the prompt by itself.
    const row = context.ui.slot({
      append: 'session.composer.top',
      render: () => (
        <Show when={shown() || secondsLeft() !== undefined}>
          <text fg={context.theme.text.muted}>{label()}</text>
        </Show>
      ),
    })

    // A dictation for the session this TUI shows goes in its prompt at the
    // cursor, the words on either side kept. One for a session it does not
    // show, or while a dialog has the keys, is left for another TUI, or for
    // Super Voice to type. It is asked for, and said placed, at the server
    // part that holds it, the one that sent the event. Then it counts down
    // and is sent, unless the user turned that off.
    const placeDictation = async (id: string, sessionID: string, location?: Location) => {
      if (sessionID !== currentSession() || !isInPrompt()) {
        return
      }
      const { text, autosend: sends } = (await voice
        .dictation({ id }, callAt(location))
        .catch(() => ({}))) as Dictation
      if (!text) {
        return
      }
      const editor = context.renderer.currentFocusedEditor
      let placed = false
      if (editor && isInPrompt()) {
        const before = editor.plainText.slice(0, editor.cursorOffset)
        const after = editor.plainText.slice(editor.cursorOffset)
        editor.insertText(spacedAt(before, after, text))
        placed = true
      }
      await voice.placed({ id, sessionID, placed }, callAt(location)).catch(() => {})
      if (placed && sends !== false) {
        await autosend.offer()
      }
    }
    // Heard again after OpenCode's background service restarts under this
    // TUI, which ends the stream OpenCode's own `events.on` hears.
    const stopDictation = keepListening(
      signal => voice.events.subscribe('dictation', { signal }),
      event => {
        const { id, sessionID } = event.data as { id: string; sessionID: string }
        const sent = (event as { location?: Location }).location
        void placeDictation(id, sessionID, sent?.directory ? sent : folderOf(sessionID))
      },
    )

    const stopReplied = keepListening(
      signal => voice.events.subscribe('replied', { signal }),
      event => {
        const sessionID = (event.data as { sessionID: string }).sessionID
        // Nothing records without the row to say so. `status` may have told
        // of this reply first.
        if (sessionID === currentSession() && shown() && armed?.sessionID !== sessionID) {
          armed = { sessionID, since: Date.now(), heard: false }
          pollIn(0)
        }
      },
    )

    // What this session's speech is doing, for the row, and to listen once a
    // reply has been read: asked often while something goes on.
    const isBusy = () => speaking() || conversation() || phase() !== 'idle' || armed !== undefined
    let pollTimer: ReturnType<typeof setTimeout> | undefined
    let isClosed = false
    const pollIn = (ms: number) => {
      clearTimeout(pollTimer)
      if (!isClosed) {
        pollTimer = setTimeout(async () => {
          await check()
          pollIn(isBusy() ? POLL_MS : QUIET_POLL_MS)
        }, ms)
      }
    }
    const check = async () => {
      const sessionID = currentSession()
      if (!sessionID) {
        setSpeaking(false)
        return
      }
      await voice
        .status({ sessionID }, about(sessionID))
        .then(status => {
          const {
            speaking: isSpeaking,
            conversation: isConversation,
            talk: isShown,
            autosend: sendsItself,
            replied,
          } = status as Status
          setSpeaking(isSpeaking)
          setConversation(isConversation)
          setShown(isShown)
          autosends = sendsItself !== false
          // A reply read aloud since the last look, though no `replied` event
          // came: one sent while OpenCode's background service restarted
          // under this TUI, before it heard events again, is lost. Its
          // reading had started by then, so once nothing plays, it has been
          // read. One read a while ago, as before the TUI started, is left
          // alone.
          if (typeof replied === 'number' && seenReplies.get(sessionID) !== replied) {
            seenReplies.set(sessionID, replied)
            if (isShown && armed?.sessionID !== sessionID && Date.now() - replied < START_WAIT_MS) {
              armed = { sessionID, since: replied, heard: true }
            }
          }
          if (!isShown) {
            armed = undefined
          }
          if (!armed || armed.sessionID !== sessionID) {
            return
          }
          if (!promptIsEmpty()) {
            // Typing calls it off.
            armed = undefined
          } else if (isSpeaking) {
            armed.heard = true
          } else if (armed.heard || Date.now() - armed.since > START_WAIT_MS) {
            armed = undefined
            void talk(sessionID)
          }
        })
        .catch(() => setSpeaking(false))
    }
    pollIn(0)

    return () => {
      isClosed = true
      clearTimeout(pollTimer)
      autosend.close()
      context.renderer.keyInput.off('keypress', onKey)
      context.renderer.keyInput.off('paste', onPaste)
      context.renderer.off('focus', onTerminalFocus)
      stopReplied()
      stopDictation()
      row()
    }
  },
})
