// SPDX-License-Identifier: GPL-3.0-only
//
// Super Voice's OpenCode plugin, the server part. It holds the connection to
// Super Voice and does what the TUI part asks; tells Super Voice of each
// session, and whether each prompt was spoken; keeps the plugin's own tools
// from the model; lets the model speak and listen only in a spoken turn, and
// tells it so; reads a spoken prompt's reply aloud, and any reply again when
// the user asks with /read; and says aloud when
// OpenCode needs the user's permission. It tells Super Voice the user is in a
// session when the TUI part asks, with the names and terms of the session's
// last prompt and reply, and lets the model keep the conversation's context
// with `context` every turn, typed or spoken, without asking. A reply the
// model said needs no answer is read without the microphone opening after it.
// It takes the messages Super Voice holds for the sessions in its folder as
// they come, and sends each as the user's prompt, queued behind the turn under
// way. A dictation the user made while in one of its sessions comes the same
// way, and goes to the TUI part, which puts it in that session's prompt. When
// the TUI part finds the prompt holds a dictation, to send it by itself, the
// session's next prompt is spoken when it holds those words, edited a little
// or not. A session the user muted gets no note that its reply is read aloud.

import { Plugin } from '@opencode/plugin'

import { SuperVoice, type Target, readPluginVersion } from './mcp'
import {
  type DictationInput,
  type DraftInput,
  type Drafted,
  type PlacedInput,
  type ReadInput,
  type SessionInput,
  type Status,
  Voice,
} from './rpc'
import { focusArgs, talkArgs } from './terms'
import { MODEL_TOOL_NAMES, NOT_SPOKEN_TO, PLUGIN_TOOL_NAMES, SPOKEN_NOTE, fieldsOf, heardOf } from './voice'

/** Super Voice's entry in OpenCode's config, which names its tools. */
const SERVER = 'super-voice'
/** The tools the model calls, as OpenCode names them. */
const VOICE_TOOLS: ReadonlySet<string> = new Set(MODEL_TOOL_NAMES.map(tool => `${SERVER}_${tool}`))
/** The tools this plugin calls itself, kept from the model. */
const PLUGIN_TOOLS = PLUGIN_TOOL_NAMES.map(tool => `${SERVER}_${tool}`)
/** The tool the model keeps the conversation's context with, every turn,
 * typed or spoken. */
const CONTEXT_TOOL = `${SERVER}_context`

/** How often the plugin makes sure it is taking the messages Super Voice
 * holds for its folder's sessions. Super Voice answers each ask as soon as a
 * message comes, or after a few seconds with none, and the plugin asks again
 * at once; one from before it waited answers at once, and is asked this often.
 * Super Voice lets a session take messages while its plugin asks within 15
 * seconds. */
const INBOX_EVERY_MS = 3_000
/** How long a dictation waits for the TUI part to take it for the prompt.
 * Super Voice types it itself when the prompt does not have it within a
 * second and a half, so by then it is nobody's. */
const DICTATION_KEPT_MS = 5_000

/** Whether a stored user message was spoken: sent by Talk, or one Super Voice
 * knew as dictated. */
function isSpoken(metadata: unknown): boolean {
  const voice = (metadata as { superVoice?: { spoken?: unknown } } | undefined)?.superVoice
  return voice?.spoken === true
}

/** Whether a stored user message was sent while the user muted its session:
 * its reply is not read aloud, so the model gets no note that it will be. */
function isMuted(metadata: unknown): boolean {
  const voice = (metadata as { superVoice?: { muted?: unknown } } | undefined)?.superVoice
  return voice?.muted === true
}

/** The placeholder title of a session from before OpenCode 2, which named
 * every new session by when it was made. */
const PLACEHOLDER_TITLE = /^(New session|Child session) - \d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$/

/** A session's title as Super Voice lists it: none for a blank one or a
 * placeholder, which say less than the session's folder. */
function titleOf(title: unknown): string | undefined {
  const name = typeof title === 'string' ? title.trim() : ''
  return name && !PLACEHOLDER_TITLE.test(name) ? name : undefined
}

/** The text of a stored message, its text parts joined. */
function textOf(message: unknown): string {
  const { text, content } = message as { text?: unknown; content?: unknown }
  if (typeof text === 'string') {
    return text
  }
  if (!Array.isArray(content)) {
    return ''
  }
  return content
    .map(part => {
      const { type, text } = part as { type?: unknown; text?: unknown }
      return type === 'text' && typeof text === 'string' ? text : ''
    })
    .join('')
}

/** Why `/read` found no reply that far back, with `count` replies to read. */
function tooFarBack(count: number): string {
  if (count === 0) {
    return 'There is no reply to read yet.'
  }
  return count === 1 ? 'There is only one reply to read: 0.' : `There are ${count} replies to read: 0 to ${count - 1}.`
}

/** Whether a stored message is the user's, or the assistant's. */
function roleOf(message: unknown): string {
  const { type, role } = message as { type?: unknown; role?: unknown }
  return typeof role === 'string' ? role : typeof type === 'string' ? type : ''
}

/** A spoken user message with the note for the model as its last part, once. */
function withNote<M>(message: M): M {
  const { content } = message as { content?: unknown }
  if (!Array.isArray(content)) {
    return message
  }
  const last = content[content.length - 1] as { type?: unknown; text?: unknown } | undefined
  if (last?.type === 'text' && last.text === SPOKEN_NOTE) {
    return message
  }
  return { ...message, content: [...content, { type: 'text', text: SPOKEN_NOTE }] }
}

export default Plugin.define({
  id: 'super-voice',
  async setup(ctx) {
    const folder = ctx.location.directory
    // Where Super Voice is and the key it gave OpenCode: OpenCode's own entry.
    let target: Target | undefined
    const reading = await ctx.mcp.transform(editor => {
      const entry = editor.get(SERVER) as { url?: unknown; headers?: unknown } | undefined
      target =
        typeof entry?.url === 'string'
          ? { url: entry.url, headers: (entry.headers as Record<string, string> | undefined) ?? {} }
          : undefined
    })
    // Said with each session, so Super Voice can tell a session still on an
    // older copy of this plugin, which OpenCode reloads by itself.
    const pluginVersion = await readPluginVersion()
    const voice = new SuperVoice(() => target, pluginVersion)
    /** Each session's turn under way: whether it was spoken. */
    const spoken = new Map<string, boolean>()
    /** The sessions whose last reply the model said needs no answer, with
     * `context`, until their next prompt: the microphone stays closed after
     * it is read, and 0 only stops it. */
    const noAnswer = new Set<string>()
    /** When each session's last reply began to be read aloud, while the
     * microphone is to open after it, until the session's next prompt. The
     * TUI part asks for it with `status`, and opens the microphone once it has
     * been read: a `replied` event sent while OpenCode's background service
     * restarts under a TUI is lost, as the TUI hears no events until it
     * subscribes again. */
    const replied = new Map<string, number>()
    /** What each session's prompt held when Super Voice said it holds what
     * the user just dictated, until the session's next prompt: that prompt
     * is spoken when it holds these words, sent by the TUI part's countdown
     * or by the user's Enter, a word or two fixed by hand. The match used
     * the dictation up, so Super Voice can't tell it by itself any more. */
    const drafted = new Map<string, string>()

    /** Each session's title, as OpenCode shows it, once it has one. */
    const titles = new Map<string, string>()
    const session = (sessionID: string) => {
      const name = titles.get(sessionID)
      return {
        id: sessionID,
        folder,
        ...(name ? { name } : {}),
        ...(pluginVersion ? { plugin_version: pluginVersion } : {}),
      }
    }
    const learnTitle = (sessionID: string, title: unknown) => {
      const name = titleOf(title)
      if (name) {
        titles.set(sessionID, name)
      }
    }
    const call = (tool: string, sessionID: string, args: Record<string, unknown> = {}, signal?: AbortSignal) =>
      voice.call(tool, { ...args, session: session(sessionID) }, signal)

    /** The session's turns, oldest first: the prompt that started each, and
     * its reply, what the assistant last wrote in it. */
    const turnsOf = async (sessionID: string) => {
      const messages = ((await ctx.session.context({ sessionID }).catch(() => [])) ?? []) as unknown[]
      const turns: Array<{ prompt: string; reply: string }> = []
      for (const message of messages) {
        const text = textOf(message).trim()
        const role = roleOf(message)
        if (!text || (role !== 'user' && role !== 'assistant')) {
          continue
        }
        if (role === 'user' || turns.length === 0) {
          turns.push({ prompt: role === 'user' ? text : '', reply: '' })
        }
        if (role === 'assistant') {
          turns[turns.length - 1].reply = text
        }
      }
      return turns
    }
    /** The last turn's prompt and reply, for what Talk listens for and the
     * reply to read. */
    const lastExchange = async (sessionID: string) =>
      (await turnsOf(sessionID)).at(-1) ?? { prompt: '', reply: '' }
    /** Each session's last prompt and reply, as its prompts and replies come,
     * for a focus claim: the user's keys ask for it, too often to read the
     * whole session each time. */
    const exchanges = new Map<string, { prompt: string; reply: string }>()
    /** The session's last prompt and reply, read once when they are not
     * known yet, as for a session opened before this plugin started. */
    const knownExchange = async (sessionID: string) => {
      const known = exchanges.get(sessionID)
      if (known) {
        return known
      }
      const read = await lastExchange(sessionID)
      exchanges.set(sessionID, read)
      return read
    }
    /** The session's replies, the last one first. */
    const replies = async (sessionID: string) =>
      (await turnsOf(sessionID))
        .map(turn => turn.reply)
        .filter(Boolean)
        .reverse()

    const hidden = await ctx.tool.transform(editor => {
      for (const tool of PLUGIN_TOOLS) {
        editor.remove(tool)
      }
    })

    // Talk's words are spoken, and so are ones the user dictated into the
    // prompt with Super Voice's shortcut, which Super Voice recognizes.
    const prompted = await ctx.session.hook('prompt', async event => {
      // Read again with each prompt: a session opened before this plugin
      // started was named before it could hear of it.
      const info = await ctx.session.get({ sessionID: event.sessionID }).catch(() => undefined)
      learnTitle(event.sessionID, (info as { title?: unknown } | undefined)?.title)
      // The reply before it stays until this one's comes.
      exchanges.set(event.sessionID, {
        prompt: event.prompt.text,
        reply: exchanges.get(event.sessionID)?.reply ?? '',
      })
      noAnswer.delete(event.sessionID)
      replied.delete(event.sessionID)
      const isTalk = isSpoken(event.metadata)
      const heard = drafted.get(event.sessionID)
      drafted.delete(event.sessionID)
      const answer = await call('turn', event.sessionID, {
        event: 'prompt',
        text: event.prompt.text,
        ...(isTalk ? { spoken: true } : heard !== undefined ? { heard } : {}),
      })
      const fields = fieldsOf(answer)
      const isPromptSpoken = isTalk || fields.spoken === true
      spoken.set(event.sessionID, isPromptSpoken)
      if (isPromptSpoken && (!isTalk || fields.muted === true)) {
        // Kept with the message, so the note goes with it in every request,
        // or stays out of every one while the session is muted.
        const voice = (event.metadata?.superVoice ?? {}) as Record<string, unknown>
        event.metadata = {
          ...event.metadata,
          superVoice: { ...voice, spoken: true, ...(fields.muted === true ? { muted: true } : {}) },
        }
      }
    })

    // Each spoken prompt carries the note itself, in every request, rather
    // than the system prompt carrying it while the last one was spoken: what
    // goes before the newest message reads the same from one request to the
    // next, so the model's prompt cache holds.
    const told = await ctx.session.hook('context', event => {
      event.messages = event.messages.map(message =>
        roleOf(message) === 'user' && isSpoken(message.metadata) && !isMuted(message.metadata)
          ? withNote(message)
          : message,
      )
    })

    const guarded = await ctx.tool.hook('execute.before', event => {
      const isVoice = VOICE_TOOLS.has(event.tool)
      if (!isVoice && event.tool !== CONTEXT_TOOL) {
        return
      }
      // `context` is called in every turn, typed or spoken.
      if (isVoice && spoken.get(event.sessionID) === false) {
        throw new Error(NOT_SPOKEN_TO)
      }
      // Named as this session, with its folder.
      event.input = { ...(event.input as Record<string, unknown>), session: session(event.sessionID) }
    })

    // The model keeps the conversation's context with Super Voice at the end
    // of every turn. It only keeps text, so it runs without asking each time;
    // a rule that refuses it still does, as OpenCode settles a refusal before
    // this hook.
    const allowed = await ctx.permission.hook('evaluate', event => {
      if (event.action === CONTEXT_TOOL && event.effect === 'ask') {
        event.effect = 'allow'
      }
    })

    /** The dictations for a session's prompt, by id, until a TUI takes one,
     * and whether the user lets each send by itself. */
    const dictations = new Map<string, { sessionID: string; text: string; autosend: boolean }>()
    const rpc = await ctx.rpc.register(Voice, {
      talk: async (input, context) => {
        const { sessionID } = input as SessionInput
        const { prompt, reply } = await lastExchange(sessionID)
        const heard = await call('listen', sessionID, talkArgs(prompt, reply), context.signal)
        if (heard.isError) {
          return { error: heard.text }
        }
        const { words, noSpeech } = heardOf(heard)
        return { text: words, noSpeech }
      },
      read: async input => {
        const { sessionID, back } = input as ReadInput
        const found = await replies(sessionID)
        const reply = found[back]
        if (reply === undefined) {
          return { error: tooFarBack(found.length) }
        }
        // The user asked for it: a typed turn does not refuse it.
        const spoke = await call('speak', sessionID, { text: reply, asked: true })
        return spoke.isError ? { error: spoke.text } : {}
      },
      stop: async input => {
        await call('stop', (input as SessionInput).sessionID)
        return {}
      },
      focus: async input => {
        const { sessionID } = input as SessionInput
        const { prompt, reply } = await knownExchange(sessionID)
        await call('session', sessionID, focusArgs(prompt, reply))
        return {}
      },
      dictation: async input => {
        // The first TUI that shows the session takes it; any other gets
        // nothing.
        const { id } = input as DictationInput
        const waiting = dictations.get(id)
        dictations.delete(id)
        return waiting ? { text: waiting.text, autosend: waiting.autosend } : {}
      },
      draft: async input => {
        const { sessionID, text } = input as DraftInput
        const answer = await call('turn', sessionID, { event: 'draft', text })
        const { dictated, answered } = fieldsOf(answer)
        const said: Drafted = { dictated: dictated === true }
        if (said.dictated && typeof answered === 'string') {
          // The dictation asked Super Voice itself, as "say that again"
          // does: it is no prompt.
          said.answered = answered
        } else if (said.dictated) {
          drafted.set(sessionID, text)
        }
        return said
      },
      placed: async input => {
        const { id, sessionID, placed } = input as PlacedInput
        await call('session', sessionID, { event: 'delivered', message: id, outcome: placed ? 'sent' : 'refused' })
        return {}
      },
      status: async input => {
        const { sessionID } = input as SessionInput
        const answer = await call('status', sessionID)
        const status = fieldsOf(answer)
        const answered: Status = {
          speaking: status.speaking === true,
          conversation: spoken.get(sessionID) === true && !noAnswer.has(sessionID),
          // Shown until Super Voice says the user turned it off.
          talk: status.talk !== false,
          // On until Super Voice says the user turned it off, as Claude
          // Code's plugin takes it.
          autosend: status.autosend !== false,
        }
        const at = replied.get(sessionID)
        if (at !== undefined) {
          answered.replied = at
        }
        return answered
      },
    })

    const idle = await ctx.session.hook('experimental.idle', async event => {
      // Read once a turn, typed or spoken, for the focus claims that follow.
      const exchange = await lastExchange(event.sessionID)
      exchanges.set(event.sessionID, exchange)
      if (spoken.get(event.sessionID) !== true) {
        return
      }
      const { reply } = exchange
      const answer = await call('turn', event.sessionID, { event: 'reply', text: reply })
      const { read: isRead, no_answer_needed: noAnswerNeeded } = fieldsOf(answer)
      // The model said with `context` that the reply needs no answer: it is
      // read, and the microphone stays closed after it.
      if (noAnswerNeeded === true) {
        noAnswer.add(event.sessionID)
      } else if (isRead === true) {
        // Kept before the event goes, so the TUI part's next look finds it
        // with the event, or without it.
        replied.set(event.sessionID, Date.now())
        await rpc.events.emit('replied', { sessionID: event.sessionID })
      }
    })

    // A message Super Voice holds for a session here goes to it as the
    // user's prompt, queued behind the turn under way. Asking for them is
    // what tells Super Voice these sessions take messages. Each is said sent,
    // or refused when OpenCode would not take it.
    const deliver = async (id: string, sessionID: string, text: string, isSpokenMessage: boolean) => {
      let outcome = 'sent'
      try {
        await ctx.session.prompt({
          sessionID,
          text,
          ...(isSpokenMessage ? { metadata: { superVoice: { spoken: true } } } : {}),
          delivery: 'queue',
        })
      } catch {
        outcome = 'refused'
      }
      await call('session', sessionID, { event: 'delivered', message: id, outcome })
    }
    /** Take the messages waiting: Super Voice answers as soon as one comes.
     * Whether it waited for them, so they can be asked for again at once. */
    const takeMessages = async (signal?: AbortSignal) => {
      const answer = await voice.call(
        'session',
        {
          event: 'inbox',
          all_in_folder: true,
          wait: true,
          dictations: true,
          session: { folder, ...(pluginVersion ? { plugin_version: pluginVersion } : {}) },
        },
        signal,
      )
      const { messages, waited } = fieldsOf(answer)
      if (answer.isError || !Array.isArray(messages)) {
        return false
      }
      for (const message of messages) {
        const {
          id,
          session: sessionID,
          text,
          spoken: isSpokenMessage,
          dictation,
          autosend,
        } = (message ?? {}) as Record<string, unknown>
        if (typeof id !== 'string' || typeof sessionID !== 'string' || typeof text !== 'string') {
          continue
        }
        if (dictation === true) {
          // For the TUI part that shows the session, to put in its prompt.
          dictations.set(id, { sessionID, text, autosend: autosend !== false })
          setTimeout(() => dictations.delete(id), DICTATION_KEPT_MS)
          void rpc.events.emit('dictation', { id, sessionID })
        } else {
          void deliver(id, sessionID, text, isSpokenMessage === true)
        }
      }
      return waited === true
    }
    const closing = new AbortController()
    let isTaking = false
    const keepTakingMessages = async () => {
      if (isTaking) {
        return
      }
      isTaking = true
      try {
        while (!closing.signal.aborted && (await takeMessages(closing.signal).catch(() => false))) {
          // Asked again at once.
        }
      } finally {
        isTaking = false
      }
    }
    const inbox = setInterval(() => void keepTakingMessages(), INBOX_EVERY_MS)
    void keepTakingMessages()

    // Sessions and permission requests come as events, from every location:
    // this instance answers for its own.
    const events = new AbortController()
    void (async () => {
      const stream = ctx.event.subscribe({
        types: ['session.created', 'session.renamed', 'session.deleted', 'permission.asked'],
        signal: events.signal,
      })
      for await (const event of stream) {
        const here = (event as { location?: { directory?: string } }).location?.directory
        if (here !== undefined && here !== folder) {
          continue
        }
        const data = event.data as { sessionID?: string; message?: string; title?: unknown }
        if (!data.sessionID) {
          continue
        }
        if (event.type === 'session.created') {
          // OpenCode keeps a session past the window it was opened in, so it
          // is listed while it is in use rather than while it is open.
          await call('session', data.sessionID, { event: 'seen' })
        } else if (event.type === 'session.renamed') {
          // OpenCode named it after its first prompt, or the user renamed it.
          learnTitle(data.sessionID, data.title)
          await call('session', data.sessionID, { event: 'seen' })
        } else if (event.type === 'session.deleted') {
          spoken.delete(data.sessionID)
          noAnswer.delete(data.sessionID)
          replied.delete(data.sessionID)
          drafted.delete(data.sessionID)
          titles.delete(data.sessionID)
          exchanges.delete(data.sessionID)
          await call('session', data.sessionID, { event: 'end' })
        } else {
          await call('announce', data.sessionID, { text: data.message || 'OpenCode needs your permission.' })
        }
      }
    })().catch(() => {})

    return async () => {
      clearInterval(inbox)
      closing.abort()
      events.abort()
      for (const registration of [reading, hidden, prompted, told, guarded, allowed, rpc, idle]) {
        await registration.dispose()
      }
    }
  },
})
