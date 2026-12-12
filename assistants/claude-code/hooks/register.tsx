// SPDX-License-Identifier: GPL-3.0-only
// The plugin's voice, a Claude Code hooks module. It works through Claude
// Code's own connection to Super Voice's MCP server, and names this session
// on every call, so what it speaks and records is this session's own.
//
// Claude speaks only after being spoken to: a reply to a spoken prompt is
// read aloud and the microphone opens after it, and Super Voice's tools are
// refused in a turn the user typed.
//
// One row above the prompt and one key, 0: `Talk` records the user and puts
// their words in the prompt box, sent after a short countdown unless they
// edit them; while speech plays, 0 stops it, and opens the microphone only
// in a spoken conversation. What `listen` hears goes through the box the
// same way. A 🔊 under each reply block reads it again.
//
// A key in the prompt box tells Super Voice the user is in this session, so a
// dictation they start with Super Voice's shortcut is heard with this
// conversation's context, and only this session sends it as spoken. Its
// words come to the plugin, which puts them in the prompt box at the cursor,
// wherever the user clicked since: sent after the countdown when the user
// lets dictated prompts send by themselves, else left for Enter. Claude
// keeps that context up to date with the `context` tool, every turn.

import { atom, read, update } from 'claude-code'
import type { EngineInterface, Register, Timer } from 'claude-code'

import type { SuperVoiceTalk } from '../types'
import { focusArgs, talkArgs } from './terms'
import { readTitle } from './title'
import {
  type Answer,
  MODEL_TOOL_NAMES,
  NOT_SPOKEN_TO,
  PLUGIN_TOOL_NAMES,
  SPOKEN_NOTE,
  fieldsOf,
  heardOf,
  heardText,
  structuredOf,
} from './voice'

const speaking = atom({ plugin: 'super-voice', key: 'isSpeaking' } as const, false)
const claudeListening = atom(
  { plugin: 'super-voice', key: 'isClaudeListening' } as const,
  false,
)
const opensMicAfter = atom(
  { plugin: 'super-voice', key: 'opensMicAfterReply' } as const,
  false,
)
const claudeWorking = atom(
  { plugin: 'super-voice', key: 'isClaudeWorking' } as const,
  false,
)
const readingAgain = atom({ plugin: 'super-voice', key: 'readingAgain' } as const, '')
const talk = atom(
  { plugin: 'super-voice', key: 'talk' } as const,
  { phase: 'idle' } as SuperVoiceTalk,
)
const showsTalk = atom({ plugin: 'super-voice', key: 'showsTalk' } as const, true)

/** This plugin's name, as `prompt.change` and `prompt.submit` name a plugin,
 * and `next.origin` the plugin that made a call. */
const NAME = 'super-voice'
/** Why Claude's call that names a session is refused. */
const SESSION_NOT_AN_ARGUMENT =
  '`session` is not an argument of this tool. Call it again without it.'
/** How often to ask the daemon while speech may be playing. */
const POLL_MS = 500
/**
 * How long to wait for speech to start after something asked for it: the
 * daemon may load its model first.
 */
const START_WAIT_MS = 10_000
/** How long the user's words wait in the prompt box before they are sent. */
const SEND_AFTER_MS = 5_000
/** How often the countdown checks the box and redraws. */
const COUNTDOWN_TICK_MS = 500
/** How long the box stays still after a key before Super Voice is asked
 * whether it holds what the user just dictated: its shortcut types the words
 * in as keys, so they come in a run. */
const DRAFT_SETTLE_MS = 800
/** How often a key in the prompt box tells Super Voice the user is in this
 * session, at most, but for a space. Super Voice holds each claim for 10
 * seconds, so it holds while the user types. */
const FOCUS_EVERY_MS = 1_000
/** Super Voice's MCP server, by its key in this plugin's `.mcp.json`. */
const SERVER_KEY = 'voice'
/** How often the session checks in: until Super Voice has heard it started,
 * which waits on Claude Code connecting; so Super Voice keeps listing it; and
 * to learn whether the user shows Talk, so the switch on the Assistants page
 * takes effect soon after it moves. */
const CHECK_IN_MS = 5_000
/** How long the session's title is sent as last read, at most: a `/rename`
 * shows up by then, or with the next prompt, whichever comes first. */
const TITLE_MS = 60_000
/** A Super Voice tool, as Claude Code names it. */
const toolName = (tool: string) => `mcp__plugin_${NAME}_${SERVER_KEY}__${tool}`
/** The tools this plugin calls itself, kept from the model. */
const PLUGIN_TOOLS: ReadonlySet<string> = new Set(PLUGIN_TOOL_NAMES.map(toolName))
/** The tools Claude calls, which speak or record: refused in a typed turn.
 * `listen` asks its question aloud. */
const MODEL_TOOLS: ReadonlySet<string> = new Set(MODEL_TOOL_NAMES.map(toolName))
const LISTEN_TOOL = toolName('listen')
/** The tool Claude keeps the conversation's context with, every turn. */
const CONTEXT_TOOL = toolName('context')

// Watching for speech.
let speechTimer: Timer | undefined
let isChecking = false
/** What the row last showed. Unknown after a reload, so the first check writes
 * whatever it finds. */
let shownSpeaking: boolean | undefined
/** Until when to keep asking while no speech has been seen. Zero once speech
 * was seen, so the first silence after it ends the watch. */
let waitUntil = 0
/** Whether this watch has heard speech, so its end is speech that finished. */
let sawSpeech = false

// The Talk button.
let phase: SuperVoiceTalk['phase'] = 'idle'
let countdownTimer: Timer | undefined
let sendAt = 0
/** The prompt box as the countdown found it. Anything else means the user is
 * editing, which stops the countdown. */
let filled: { text: string; cursor: number } | undefined
/** Waits for the box to stay still after a key, to check it for a dictation. */
let draftTimer: Timer | undefined
/** When Super Voice was last told the user is in this session, by
 * `$.clock`. */
let focusedAt: number | undefined
/** Claude's `listen` call waiting on the user's answer, which they can check
 * in the prompt box first: what to hand it once it is sent. */
let pendingAnswer: ((text: string | undefined) => void) | undefined
/** Claude's running main turn, which sending the user's words stops first,
 * as their Ctrl+Enter does: a plugin's prompt otherwise waits for it to end. */
let runningTurnId: string | undefined
/** The user stopped Claude (Esc, Ctrl+C) and has sent nothing since. Claude
 * Code refuses a plugin's prompt until they do, so words wait for their
 * Enter. */
let isStopHeld = false
/** A message a client of Super Voice sent this session, as the user: a
 * prompt to send Claude, spoken or typed. */
type Message = { id: string; text: string; isSpoken: boolean }
/** The messages taken from Super Voice and not sent yet, oldest first. */
let inbox: Message[] = []
/** A message is being sent: one at a time. */
let isDelivering = false
/** An `inbox` call is under way, which Super Voice answers as soon as a
 * message comes: one at a time. */
let isTakingMessages = false
/** The background task Claude Code moved Talk's recording to, which Talk
 * stopped: its notification is kept from Claude. */
let stoppedTask: string | undefined

// Listening after a spoken reply.
/** The words Talk put in the box since the last prompt was sent. */
let talked: string | undefined
/** The prompt now being answered was spoken, so its reply is read aloud, and
 * Claude may speak and listen. */
let isTurnSpoken = false
/** The main agent's last prompt and reply, which Talk picks the names and
 * terms of the conversation from. */
let lastPrompt = ''
let lastReply = ''
/** The reply being read answers a spoken prompt: when it has been read to the
 * end, or the user stops it, open the microphone. Typing calls it off. */
let armed = false


// This session, as Super Voice's tools are told it.
/** The folder the session works in; empty when it could not be read. */
let folder: string | undefined
/** The session id Super Voice was last told started. */
let openedId: string | undefined
/** The session's title, as Claude Code shows it, sent as its `name`; none
 * when it has none, or it could not be read. See `title.ts`. */
let title: string | undefined
/** When the title was last read, by `$.clock`; none to read it again on the
 * next call, as each prompt asks. */
let titleReadAt: number | undefined
let checkInTimer: Timer | undefined
/** A check-in is under way: one waiting on Claude Code's connection can
 * outlast the timer's beat. */
let isCheckingIn = false

/** This plugin's version, as its manifest says: the Super Voice release
 * that wrote it. Sent with the session, so Super Voice can tell a session
 * still on an older copy, until `/reload-plugins` loads the new one. `null`
 * until read; none when the manifest says none, as in a checkout. */
let pluginVersion: string | undefined | null = null

/** Super Voice's MCP server as Claude Code names it, once connected. */
let server = `plugin:${NAME}:${SERVER_KEY}`

/** Claude Code's notice, in place of a tool's answer, that it moved the call
 * to the background: past its wait (two minutes unless the user set
 * another), or for a message the user sent meanwhile. The call runs on, and
 * its answer reaches Claude as a task notification. */
const MOVED_TO_BACKGROUND =
  /^MCP tool "[^"\n]+" (?:is still running after [^.\n]+\. It was moved|was moved) to the background as task (\S+) /

/** The task `text`, a tool's answer, says Claude Code moved the call to. */
function movedToBackground(text: string): string | undefined {
  return MOVED_TO_BACKGROUND.exec(text)?.[1]
}

/** Whether `origin`, the one that changed or sent the prompt, is this
 * plugin. */
function isOwnOrigin(origin: { kind: string }): boolean {
  return origin.kind === 'plugin' && (origin as { name?: string }).name === NAME
}

/** The version a plugin manifest, `text`, states; none when it states
 * none, or is not JSON. */
function versionOf(text: string): string | undefined {
  try {
    const version = (JSON.parse(text) as { version?: unknown } | null)?.version
    return typeof version === 'string' && version.trim() ? version.trim() : undefined
  } catch {
    return undefined
  }
}

/** This plugin's version, read from its manifest once a load: the copy
 * Claude Code loaded, which a reload reads again. */
async function pluginVersionNow($: EngineInterface): Promise<string | undefined> {
  if (pluginVersion === null) {
    pluginVersion = await $.fs
      .read(`${$.plugin.root}/.claude-plugin/plugin.json`)
      .then(versionOf)
      .catch(() => undefined)
  }
  return pluginVersion
}

/** This session as Super Voice's tools take it: `id` when given, else the
 * session's own, with its title as its `name` when it has one, and the
 * version of this plugin. */
async function sessionOf($: EngineInterface, id?: string) {
  if (folder === undefined) {
    folder = await $.session.cwd().catch(() => '')
  }
  // The title is this session's: one ended before, as after `/clear`, is
  // told with no name.
  const name = id === undefined ? await titleNow($) : undefined
  const version = await pluginVersionNow($)
  return {
    id: id ?? (await $.session.id()),
    ...(folder ? { folder } : {}),
    ...(name ? { name } : {}),
    ...(version ? { plugin_version: version } : {}),
  }
}

/** The session's title, read again once a prompt was sent since, or once
 * it is a minute old: not on every call, which the check-ins make every few
 * seconds. */
async function titleNow($: EngineInterface): Promise<string | undefined> {
  // Without a clock, it is read once a prompt.
  const now = await $.clock.now().catch(() => undefined)
  const isOld = now !== undefined && titleReadAt !== undefined && now - titleReadAt >= TITLE_MS
  if (titleReadAt === undefined || isOld) {
    titleReadAt = now ?? 0
    title = await readTitle($)
  }
  return title
}

/** Read the title again with the next call: the user may have renamed the
 * session. */
function readTitleAgain() {
  titleReadAt = undefined
}

/** Call one of Super Voice's tools for this session, or for session `id`,
 * through Claude Code's own connection: its answer, an error with no text
 * when the call failed. */
async function call(
  $: EngineInterface,
  tool: string,
  args: Record<string, unknown> = {},
  id?: string,
): Promise<Answer> {
  try {
    const result = await $.mcp.call(server, tool, { ...args, session: await sessionOf($, id) })
    const text = result.content.map(block => (block.type === 'text' ? block.text : '')).join('')
    return { text, isError: result.isError, structured: result.structuredContent }
  } catch {
    return { text: '', isError: true }
  }
}

/** What Super Voice made of a prompt: whether it was spoken, and what it did
 * instead of letting Claude answer, when the prompt asked Super Voice itself,
 * as a spoken "say that again" asks for the last reply. */
type ToldPrompt = { isSpoken: boolean; isMuted: boolean; answered?: string }

/** Tell Super Voice of the prompt the user sent, and whether it was spoken:
 * `said` when the plugin knows, true for Talk's own prompt and false for one
 * sent from another device. Otherwise as Super Voice says: spoken when it
 * still holds `heard`, the words Talk put in the box, though the user may
 * have touched them up, or what they dictated into the box with Super
 * Voice's own shortcut. Typed, when Super Voice can't say. A prompt Super
 * Voice answered itself is not Claude's to see. */
async function tellPrompt(
  $: EngineInterface,
  text: string,
  said: boolean | undefined,
  heard?: string,
): Promise<ToldPrompt> {
  const answer = await call($, 'turn', {
    event: 'prompt',
    text,
    ...(said === undefined ? {} : { spoken: said }),
    ...(heard ? { heard } : {}),
  })
  const { spoken, answered, muted } = fieldsOf(answer)
  if (typeof answered === 'string') {
    return { isSpoken: false, isMuted: false, answered }
  }
  // Muted, the reply is not read aloud, so Claude is not told it will be.
  return { isSpoken: said ?? spoken === true, isMuted: muted === true }
}

/** `tellPrompt`, for a prompt that goes to Claude whatever Super Voice
 * says: whether it was spoken. */
async function promptWasSpoken(
  $: EngineInterface,
  text: string,
  said: boolean | undefined,
  heard?: string,
): Promise<boolean> {
  return (await tellPrompt($, text, said, heard)).isSpoken
}

type VoiceStatus = { isSpeaking: boolean; isListening: boolean; autosends: boolean }

/** Whether this session's own speech plays, and whether it records; and
 * whether the user lets a prompt dictated into it be sent by itself. Nothing
 * when Super Voice can't say. */
async function voiceStatus($: EngineInterface): Promise<VoiceStatus | undefined> {
  const answer = await call($, 'status')
  if (answer.isError) {
    return undefined
  }
  const {
    speaking: isSpeaking,
    listening: isListening,
    talk: isShown,
    autosend,
  } = fieldsOf(answer)
  if (typeof isShown === 'boolean' && isShown !== (await read($, showsTalk))) {
    await update($, showsTalk, () => isShown)
  }
  return {
    isSpeaking: isSpeaking === true,
    isListening: isListening === true,
    autosends: autosend !== false,
  }
}

/** Tell Super Voice this session is open, and check in while it is, which
 * also learns whether the user shows Talk. A new session id, as after
 * `/clear`, ends the one before. */
async function checkIn($: EngineInterface) {
  if (isCheckingIn) {
    return
  }
  isCheckingIn = true
  try {
    await checkInOnce($)
  } finally {
    isCheckingIn = false
  }
}

async function checkInOnce($: EngineInterface) {
  const id = await $.session.id()
  if (openedId === id) {
    await voiceStatus($)
    void keepTakingMessages($)
    return
  }
  // Claude Code may still be connecting to Super Voice as the session starts.
  const voice = await $.mcp.connect(SERVER_KEY).catch(() => undefined)
  if (!voice?.isConnected) {
    return
  }
  server = voice.server
  // A new session reads its own title.
  readTitleAgain()
  if (openedId !== undefined) {
    await call($, 'session', { event: 'end' }, openedId)
    // A new conversation, as after `/clear`: the old one's terms are not its.
    lastPrompt = ''
    lastReply = ''
  }
  const started = await call($, 'session', { event: 'start' })
  // Not yet: the next check-in tries again.
  if (!started.isError) {
    openedId = id
    void keepTakingMessages($)
  }
}

/** Take the messages Super Voice holds for this session as they come, while
 * the session is open: Super Voice answers each `inbox` as soon as one comes,
 * or after a few seconds with none, and the next is asked at once. A Super
 * Voice that answers at once, as one from before it waited, is asked again
 * with the next check-in. Asking is also what tells Super Voice this session
 * takes messages. */
async function keepTakingMessages($: EngineInterface) {
  if (isTakingMessages) {
    return
  }
  isTakingMessages = true
  try {
    while (openedId !== undefined && (await takeMessages($))) {
      // Asked again at once.
    }
  } finally {
    isTakingMessages = false
  }
}

/** Take the messages Super Voice holds for this session: send each prompt,
 * and put each dictation in the prompt box. Whether Super Voice waited for
 * them, so they can be asked for again at once. */
async function takeMessages($: EngineInterface): Promise<boolean> {
  const answer = await call($, 'session', { event: 'inbox', wait: true, dictations: true })
  if (answer.isError) {
    return false
  }
  const { messages, waited } = fieldsOf(answer)
  if (!Array.isArray(messages)) {
    return false
  }
  for (const message of messages) {
    const { id, text, spoken, dictation, autosend } = (message ?? {}) as Record<string, unknown>
    if (typeof id !== 'string' || typeof text !== 'string' || !text.trim()) {
      continue
    }
    if (dictation === true) {
      void placeDictation($, { id, text, autosends: autosend !== false })
    } else {
      inbox.push({ id, text, isSpoken: spoken === true })
    }
  }
  void deliverNext($)
  return waited === true
}

/** What the user dictated with Super Voice's shortcut while in this session,
 * for the prompt box, and whether they let it send by itself. */
type Dictated = { id: string; text: string; autosends: boolean }

/** Put a dictation in the prompt box, at the cursor, as typing it would:
 * spaced from the words on either side, which stay. Super Voice is told it is
 * there, or types it itself when it is not. Sent after the countdown when the
 * user lets dictated prompts send by themselves, as a dictation typed into
 * the box is; otherwise left there for Enter, which counts it as spoken. */
async function placeDictation($: EngineInterface, dictated: Dictated) {
  const box = await $.prompt.read()
  const before = box.text.slice(0, box.cursor)
  const after = box.text.slice(box.cursor)
  const lead = before && !/\s$/.test(before) ? ' ' : ''
  const trail = after && !/^\s/.test(after) ? ' ' : ''
  const filled = await $.prompt
    .fill({
      text: `${lead}${dictated.text}${trail}`,
      mode: 'insert',
      cursor: box.cursor + lead.length + dictated.text.length,
    })
    .catch(() => undefined)
  const isFilled = filled?.isFilled === true
  await call($, 'session', {
    event: 'delivered',
    message: dictated.id,
    outcome: isFilled ? 'sent' : 'refused',
  })
  if (isFilled && dictated.autosends && phase === 'idle' && pendingAnswer === undefined) {
    await offerDraft($, await $.prompt.read())
  }
}

/** Send the next message as the user's prompt, once Claude is free: no turn
 * running, nothing in Talk, no question waiting for its answer. Each says
 * how it went. One Claude Code refuses, as after the user's Stop, is not
 * sent again. */
async function deliverNext($: EngineInterface) {
  if (isDelivering) {
    return
  }
  isDelivering = true
  try {
    while (
      inbox.length > 0 &&
      runningTurnId === undefined &&
      phase === 'idle' &&
      pendingAnswer === undefined
    ) {
      const message = inbox.shift() as Message
      await deliver($, message)
    }
  } finally {
    isDelivering = false
  }
}

async function deliver($: EngineInterface, message: Message) {
  readTitleAgain()
  const told = await tellPrompt($, message.text, message.isSpoken)
  if (told.answered !== undefined) {
    // Super Voice answered it itself, as "say that again" reads the last
    // reply: Claude never sees it.
    await call($, 'session', { event: 'delivered', message: message.id, outcome: 'sent' })
    return
  }
  lastPrompt = message.text
  isTurnSpoken = message.isSpoken
  await setArmed($, false)
  if (message.isSpoken && !told.isMuted) {
    await $.session
      .append({ message: { type: 'user', content: [{ type: 'text', text: SPOKEN_NOTE }] } })
      .catch(() => undefined)
  }
  const sent = await $.prompt
    .submit({ text: message.text, asUser: true })
    .catch(() => undefined)
  const isSent = sent !== undefined && sent.drop === undefined
  if (!isSent) {
    isTurnSpoken = false
  }
  await call($, 'session', {
    event: 'delivered',
    message: message.id,
    outcome: isSent ? 'sent' : 'refused',
  })
}

async function setArmed($: EngineInterface, isArmed: boolean) {
  if (armed !== isArmed) {
    armed = isArmed
    await update($, opensMicAfter, () => isArmed)
  }
}

async function showSpeaking($: EngineInterface, isOn: boolean) {
  if (shownSpeaking !== isOn) {
    shownSpeaking = isOn
    await update($, speaking, () => isOn)
  }
}

async function checkSpeech($: EngineInterface) {
  if (isChecking) {
    return
  }
  isChecking = true
  try {
    const isOn = (await voiceStatus($))?.isSpeaking ?? false
    await showSpeaking($, isOn)
    if (isOn) {
      waitUntil = 0
      sawSpeech = true
    } else if ((await $.clock.now()) >= waitUntil) {
      speechTimer?.cancel()
      speechTimer = undefined
      const isReplyRead = sawSpeech && armed
      sawSpeech = false
      await setArmed($, false)
      // Whatever a 🔊 was reading has ended, or never started.
      await update($, readingAgain, () => '')
      // With Talk not shown, nothing records without a row to say so.
      if (isReplyRead && (await read($, showsTalk))) {
        void startTalk($)
      }
    }
  } finally {
    isChecking = false
  }
}

/** Ask the daemon until the speech that was just asked for has played. */
async function watchSpeech($: EngineInterface) {
  waitUntil = (await $.clock.now()) + START_WAIT_MS
  sawSpeech = false
  speechTimer ??= $.clock.every(POLL_MS, () => void checkSpeech($))
}

async function stopSpeaking($: EngineInterface) {
  await setArmed($, false)
  await showSpeaking($, false)
  await update($, readingAgain, () => '')
  await call($, 'stop')
}

/** 0 while speech plays: it always stops. Cutting off Claude's reply to a
 * spoken prompt is the user's turn to talk, so the microphone opens; any other
 * speech, like a 🔊 or another session's, just stops. Cutting off a question
 * of Claude's `listen` needs nothing more: it records once the question
 * stops. */
async function pressStopSpeaking($: EngineInterface) {
  const isConversation = armed
  // The stop comes first, whatever else is going on.
  await stopSpeaking($)
  if (isConversation && !(await read($, claudeListening)) && phase === 'idle') {
    await startTalk($)
  }
}

/** Tell Super Voice Claude answered the turn with `answer`. Super Voice reads
 * the reply to a spoken prompt aloud; once it has been read, the microphone
 * opens, unless Claude said with `context` that the reply needs no answer. */
async function replied($: EngineInterface, answer: string) {
  const turn = await call($, 'turn', { event: 'reply', text: answer })
  if (turn.isError) {
    $.ui.toast(turn.text || 'Could not read the reply aloud.')
    return
  }
  const { read: isRead, no_answer_needed: noAnswerNeeded } = fieldsOf(turn)
  if (isRead === true) {
    await setArmed($, noAnswerNeeded !== true)
    await watchSpeech($)
  }
}

/** Read one of Claude's reply blocks aloud again, or stop it when it is the
 * one being read: the button is a toggle. */
async function readAgain($: EngineInterface, key: string, text: string) {
  // Hearing a reply again is not a turn to answer.
  await setArmed($, false)
  if ((await read($, readingAgain)) === key) {
    await stopSpeaking($)
    return
  }
  await update($, readingAgain, () => key)
  // The user asked for it: a typed turn does not refuse it.
  const spoken = await call($, 'speak', { text, asked: true })
  if (spoken.isError) {
    await update($, readingAgain, () => '')
    $.ui.toast(spoken.text || 'Could not read it aloud.')
    return
  }
  await watchSpeech($)
}

async function setTalk($: EngineInterface, next: SuperVoiceTalk) {
  phase = next.phase
  await update($, talk, () => next)
}

/** Record the user, then put their words in the prompt box. Returns once the
 * recording has started; the rest runs on. */
async function startTalk($: EngineInterface) {
  if (phase !== 'idle') {
    return
  }
  if ((await voiceStatus($))?.isListening) {
    $.ui.toast('Super Voice is already recording.')
    return
  }
  await setTalk($, { phase: 'recording' })
  // Claude's voice would be recorded too.
  await stopSpeaking($)
  void recordAndFill($)
}

async function recordAndFill($: EngineInterface) {
  let words = ''
  const heard = await call($, 'listen', talkArgs(lastPrompt, lastReply))
  const movedAs = heard.isError ? undefined : movedToBackground(heard.text)
  if (heard.isError) {
    $.ui.toast(heard.text || 'Could not record.')
  } else if (movedAs !== undefined) {
    // What the user said would reach Claude when the recording ends, not
    // the prompt box. So it ends now, and Claude is kept from it.
    stoppedTask = movedAs
    await call($, 'stop')
    $.ui.toast('Talk stopped: it recorded longer than Claude Code waits.')
  } else {
    const said = heardOf(heard)
    if (said.noSpeech) {
      $.ui.toast('No speech heard.')
    }
    words = said.words
  }
  if (!words) {
    await setTalk($, { phase: 'idle' })
    return
  }
  await fillAndCount($, words)
}

/** Stop the recording of Claude's `listen` call: it answers with what it
 * heard. */
async function stopClaudesListening($: EngineInterface) {
  await setTalk($, { phase: 'transcribing' })
  await call($, 'stop')
}

/** Put what `listen` heard in the prompt box, and resolve with it once it is
 * sent: by the countdown as it stands, or by the user's Enter as they edited
 * it. Nothing when the turn is stopped first; the words stay in the box. */
function reviewAnswer(
  $: EngineInterface,
  words: string,
  signal: AbortSignal,
): Promise<string | undefined> {
  return new Promise(resolve => {
    pendingAnswer = resolve
    signal.addEventListener('abort', () => void finishAnswer($, undefined))
    void fillAndCount($, words)
  })
}

async function finishAnswer($: EngineInterface, text: string | undefined) {
  const resolve = pendingAnswer
  if (resolve === undefined) {
    return
  }
  pendingAnswer = undefined
  await stopCountdown($)
  if (text !== undefined) {
    await $.prompt.fill({ text: '' })
  }
  resolve(text)
}

async function stopListening($: EngineInterface) {
  if (phase !== 'recording') {
    // The row outlived its recording: nothing here is waiting on one.
    await setTalk($, { phase: 'idle' })
    return
  }
  // Shown before the stop, so a quick transcript is not drawn over by it.
  await setTalk($, { phase: 'transcribing' })
  // The recording ends and `recordAndFill` carries on with what was heard.
  await call($, 'stop')
}

/** Put the words in the box after any draft, and send them unless the user
 * starts editing first. */
async function fillAndCount($: EngineInterface, words: string) {
  const draft = (await $.prompt.read()).text.trimEnd()
  const box = await $.prompt.fill({ text: draft ? `${draft} ${words}` : words })
  if (!box.isFilled) {
    if (pendingAnswer !== undefined) {
      // No box to check it in: Claude gets the words as heard.
      await finishAnswer($, words)
      return
    }
    $.ui.toast('Could not fill the prompt box.')
    await setTalk($, { phase: 'idle' })
    return
  }
  if (pendingAnswer === undefined) {
    talked = talked ? `${talked} ${words}` : words
  }
  await startCountdown($, box)
}

/** Send the box as it stands once the countdown runs out, unless the user
 * starts editing first. */
async function startCountdown($: EngineInterface, box: { text: string; cursor: number }) {
  if (isStopHeld && pendingAnswer === undefined) {
    await waitForEnter($)
    return
  }
  filled = { text: box.text, cursor: box.cursor }
  sendAt = (await $.clock.now()) + SEND_AFTER_MS
  await setTalk($, { phase: 'countdown', secondsLeft: Math.ceil(SEND_AFTER_MS / 1000) })
  countdownTimer = $.clock.every(COUNTDOWN_TICK_MS, () => void tick($))
}

/** Tell Super Voice the user is in this session, with the conversation's
 * terms, unless it was told less than a second ago: a dictation they start
 * while it holds is this session's. A space is told at once: Super Voice may
 * have typed it to find the session a dictation is for, and erases it only
 * when the session answers. */
async function claimFocus($: EngineInterface, space: boolean) {
  const now = await $.clock.now().catch(() => undefined)
  if (
    now === undefined ||
    (!space && focusedAt !== undefined && now - focusedAt < FOCUS_EVERY_MS)
  ) {
    return
  }
  focusedAt = now
  await call($, 'session', focusArgs(lastPrompt, lastReply))
}

/** The box stayed still after the user's keys. When it holds what they just
 * dictated with Super Voice's shortcut, it counts down and is sent as
 * spoken, as Talk's words are, unless the user turned that off: then the
 * dictation is left for Enter, which still counts it as spoken. */
async function checkDraft($: EngineInterface) {
  draftTimer = undefined
  if (phase !== 'idle' || pendingAnswer !== undefined) {
    return
  }
  if (!(await voiceStatus($))?.autosends) {
    return
  }
  await offerDraft($, await $.prompt.read())
}

/** When `box`, the prompt box, holds what the user just dictated, it counts
 * down and is sent as spoken; a dictation that asked Super Voice itself, as
 * "say that again" does, is cleared from it. */
async function offerDraft($: EngineInterface, box: { text: string; cursor: number }) {
  if (!box.text.trim()) {
    return
  }
  const answer = await call($, 'turn', { event: 'draft', text: box.text })
  const { dictated, answered } = fieldsOf(answer)
  if (dictated !== true) {
    return
  }
  if (typeof answered === 'string') {
    // The dictation asked Super Voice itself, as "say that again" asks for
    // the last reply, which it reads aloud: the words are not a prompt. Left
    // alone if the user went on typing meanwhile.
    const now = await $.prompt.read()
    if (phase === 'idle' && now.text === box.text) {
      await $.prompt.fill({ text: '' })
    }
    return
  }
  // The match used the dictation up: Enter counts it as spoken from here on,
  // the user's words held against these.
  talked = box.text
  // The user may have gone on typing while Super Voice was asked.
  const now = await $.prompt.read()
  if (phase !== 'idle' || now.text !== box.text || now.cursor !== box.cursor) {
    return
  }
  await startCountdown($, now)
}

async function tick($: EngineInterface) {
  if (phase !== 'countdown' || filled === undefined) {
    return
  }
  // A click that moves the cursor fires no edit, so look at the box.
  const box = await $.prompt.read()
  if (box.text !== filled.text || box.cursor !== filled.cursor) {
    await stopCountdown($)
    return
  }
  const left = sendAt - (await $.clock.now())
  if (left > 0) {
    const secondsLeft = Math.ceil(left / 1000)
    const shownTalk = await read($, talk)
    if (shownTalk.phase !== 'countdown' || shownTalk.secondsLeft !== secondsLeft) {
      await setTalk($, { phase: 'countdown', secondsLeft })
    }
    return
  }
  if (pendingAnswer !== undefined) {
    await finishAnswer($, box.text)
    return
  }
  await stopCountdown($)
  await $.prompt.fill({ text: '' })
  if (runningTurnId !== undefined) {
    // Said while Claude works: it should hear it now, not when it is done.
    await $.turn.abort({ turnId: runningTurnId }).catch(() => undefined)
  }
  // Claude Code runs none of this mod's own hooks for a prompt it sends
  // itself, `prompt.submit` included, so the prompt is told here: Talk's, or
  // one dictated into the box.
  readTitleAgain()
  const told = await tellPrompt($, box.text, true)
  talked = undefined
  if (told.answered !== undefined) {
    // Super Voice answered it itself, as it reads the last reply again for
    // "say that again": Claude never sees it.
    return
  }
  lastPrompt = box.text
  isTurnSpoken = true
  await setArmed($, false)
  // Nor can the prompt carry the note a hook adds to a spoken one: Claude
  // gets it as a row of its own, which goes out with the prompt's turn. Not
  // while the user muted the session: its reply is not read aloud.
  if (!told.isMuted) {
    await $.session
      .append({ message: { type: 'user', content: [{ type: 'text', text: SPOKEN_NOTE }] } })
      .catch(() => undefined)
  }
  // The words are the user's own, so Claude reads them bare. Hooks and
  // permission checks still see this mod as the sender.
  const sent = await $.prompt.submit({ text: box.text, asUser: true }).catch(() => undefined)
  if (sent === undefined || sent.drop !== undefined) {
    // Refused, as after a Stop: the words go back for the user's Enter, which
    // still counts them as spoken.
    isStopHeld = true
    talked = box.text
    await $.prompt.fill({ text: box.text })
    await waitForEnter($)
  }
}

/** Leave the words in the box for the user's Enter: Claude Code would refuse
 * this plugin's prompt. Enter still sends them as spoken. */
async function waitForEnter($: EngineInterface) {
  countdownTimer?.cancel()
  countdownTimer = undefined
  filled = undefined
  await setTalk($, { phase: 'held' })
}

async function stopCountdown($: EngineInterface) {
  countdownTimer?.cancel()
  countdownTimer = undefined
  filled = undefined
  // An answer the user is editing still waits for their Enter.
  await setTalk($, pendingAnswer === undefined ? { phase: 'idle' } : { phase: 'editing' })
}

export const register: Register = on => {
  // The session's state outlives a reload, but the recording, countdown and
  // speech watch of the copy before do not. Start the rows over to match.
  on('session.start', async ($, e, next) => {
    await update($, talk, () => ({ phase: 'idle' }))
    await update($, speaking, () => false)
    await update($, claudeListening, () => false)
    await update($, opensMicAfter, () => false)
    await update($, claudeWorking, () => false)
    await update($, readingAgain, () => '')
    // A reload starts the session's check-ins over too. The Talk switch is
    // kept as last seen until Super Voice says. The version is the copy
    // just loaded: read now, before Super Voice may write a newer one.
    openedId = undefined
    readTitleAgain()
    pluginVersion = null
    await pluginVersionNow($)
    checkInTimer?.cancel()
    checkInTimer = $.clock.every(CHECK_IN_MS, () => void checkIn($))
    void checkIn($)
    return next(e)
  })

  on('session.end', async ($, e, next) => {
    checkInTimer?.cancel()
    checkInTimer = undefined
    await call($, 'session', { event: 'end' }, e.sessionId)
    openedId = undefined
    return next(e)
  })

  // The tools this plugin calls itself are not the model's.
  on('tool.offer', async ($, e, next) =>
    PLUGIN_TOOLS.has(e.tool) ? { isOffered: false } : next(e),
  )

  // Claude keeps the conversation's context with Super Voice at the end of
  // every turn. It only keeps text, so it runs without asking each time; a
  // rule that refuses it still does.
  on('tool.check', { tool: CONTEXT_TOOL }, async ($, e, next) => {
    const verdict = await next(e)
    return verdict.decision === 'ask' ? { decision: 'allow' } : verdict
  })

  // Claude Code holds this plugin's prompts from now until the user sends
  // one. Noted before any await, as the Stop does not wait for this hook.
  on('session.stop', async ($, e, next) => {
    isStopHeld = true
    if (phase === 'countdown' && pendingAnswer === undefined) {
      await waitForEnter($)
    }
    return next(e)
  })

  on('turn.start', async ($, e, next) => {
    if (e.agentId === undefined) {
      runningTurnId = e.turnId
      await update($, claudeWorking, () => true)
    }
    return next(e)
  })

  // A reply to a spoken prompt is read aloud, and the microphone opens after
  // it. A reply to a typed one stays silent.
  on('turn.complete', async ($, e, next) => {
    if (e.agentId === undefined) {
      runningTurnId = undefined
      await update($, claudeWorking, () => false)
      if (e.answer.trim()) {
        lastReply = e.answer
      }
      if (e.isAborted) {
        // A spoken prompt that stopped this turn is still to be answered.
        await setArmed($, false)
      } else {
        isTurnSpoken = false
        await replied($, e.answer)
      }
      // A message that waited for Claude to be free goes now.
      void deliverNext($)
    }
    return next(e)
  })

  on('tool.call', async ($, e, next) => {
    if (!MODEL_TOOLS.has(e.tool)) {
      return next(e)
    }
    // This plugin's own calls, as Talk and reading a reply make them. Claude
    // Code runs a call this plugin makes inside one of its own hooks through
    // this hook too, and reading a reply comes after its turn is over.
    if (next.origin.plugin === NAME) {
      return next(e)
    }
    // The session is this plugin's to name, and no tool declares it.
    if ('session' in e) {
      return { deny: SESSION_NOT_AN_ARGUMENT }
    }
    // Claude speaks only after being spoken to.
    if (!isTurnSpoken) {
      return { deny: NOT_SPOKEN_TO }
    }
    // The call goes on as Claude made it: auto mode's verdict holds only for
    // that. Super Voice knows its session by its connection, which this
    // plugin's own calls name.
    await watchSpeech($)
    if (e.tool !== LISTEN_TOOL) {
      return next(e)
    }
    // Claude has the microphone: no Talk button until it is done.
    await update($, claudeListening, () => true)
    try {
      return await next(e)
    } finally {
      await update($, claudeListening, () => false)
    }
  })

  // What `listen` heard goes through the prompt box, as Talk's words do:
  // Claude gets it once it is sent, as the user left it.
  on('tool.run', { tool: LISTEN_TOOL }, async ($, e, next) => {
    const heard = await next(e)
    if (phase === 'transcribing') {
      await setTalk($, { phase: 'idle' })
    }
    if (heard.deny !== undefined || heard.isError) {
      return heard
    }
    const text = (heard.text ?? '').trim()
    // Claude Code moved the call to the background: its answer is that
    // notice, not what the user said. The recording goes on, and its words
    // reach Claude as the task's notification when it ends, so nothing goes
    // in the prompt box now.
    if (movedToBackground(text) !== undefined) {
      return heard
    }
    const { words, noSpeech } = heardOf({
      text,
      isError: false,
      structured: structuredOf(heard.result),
    })
    if (noSpeech) {
      // Nothing was said: the user stopped the recording or stayed quiet. The
      // question is dismissed, so Claude's turn ends here, as the user's Esc
      // would end it, with nothing for it to answer.
      if (runningTurnId !== undefined) {
        await $.turn.abort({ turnId: runningTurnId }).catch(() => undefined)
      }
      return heard
    }
    if (phase !== 'idle') {
      return heard
    }
    let answer: { text: string | undefined } | undefined
    void reviewAnswer($, words, next.signal).then(text => {
      answer = { text }
    })
    // A hook's own time is bounded, and waiting on a promise counts against
    // it; time inside a `$` call does not. So wait for the user through short
    // sleeps on the host.
    while (answer === undefined) {
      await $.process.run(['sleep', '0.25'], { timeoutMs: 5000 }).catch(() => undefined)
    }
    // Claude gets the box as sent, in the JSON Super Voice answers with.
    return answer.text === undefined ? heard : { result: heardText(answer.text) }
  })

  // A key in the box, a cursor move included: the user is editing, or about
  // to type instead of talk. Super Voice's shortcut types the words it heard
  // in as keys too, so once they stop the box is checked for them. The user
  // is in this session, which Super Voice is told without holding the key.
  on('prompt.edit', async ($, e, next) => {
    void claimFocus($, e.inputText === ' ')
    await setArmed($, false)
    if (phase === 'countdown' || phase === 'held') {
      await stopCountdown($)
    }
    draftTimer?.cancel()
    draftTimer = $.clock.after(DRAFT_SETTLE_MS, () => void checkDraft($))
    return next(e)
  })

  // A recalled history entry, a clear, another plugin's fill.
  on('prompt.change', async ($, e, next) => {
    if ((phase === 'countdown' || phase === 'held') && !isOwnOrigin(e.origin)) {
      await stopCountdown($)
    }
    return next(e)
  })

  on('prompt.submit', async ($, e, next) => {
    // The end of a recording Talk stopped: what it heard went to no prompt
    // box, so it is not Claude's to answer.
    if (
      e.origin.kind === 'task-notification' &&
      stoppedTask !== undefined &&
      e.text.includes(`<task-id>${stoppedTask}</task-id>`)
    ) {
      stoppedTask = undefined
      return { drop: 'The end of a recording Talk stopped.' }
    }
    // The user's own prompt: sent with Enter here, or from another device
    // through Remote Control.
    const isUsers = e.origin.kind === 'composer' || e.origin.kind === 'bridge'
    // A prompt the user sends silences what this session was reading. One
    // that only arrives, like a background task's end, does not: its own
    // reply waits for this one to be read.
    if (isUsers && (await read($, speaking))) {
      void stopSpeaking($)
    }
    // The user's own prompt ends the hold a Stop put on this plugin's.
    if (e.origin.kind === 'composer') {
      isStopHeld = false
    }
    if (e.origin.kind === 'composer' && pendingAnswer !== undefined) {
      // Enter on an answer to Claude's question: it goes to the waiting
      // `listen` call, not into the queue as a prompt.
      await finishAnswer($, e.text)
      return { drop: "Sent as the answer to Claude's question." }
    }
    // Another plugin's prompt is neither the user's nor Talk's. Talk's own
    // never comes here: Talk tells Super Voice of it as it sends it.
    if (!isUsers) {
      // A turn Claude Code starts without the user, as for a background
      // task's end or a scheduled prompt, is a typed one: its reply stays
      // silent, and no microphone opens after it. Super Voice is told, or it
      // would take the turn for the spoken one before it. Delivered into a
      // running turn instead, it is part of that turn, whose reply answers
      // the user's prompt.
      if (e.turnId === undefined && !isOwnOrigin(e.origin)) {
        isTurnSpoken = false
        await promptWasSpoken($, e.text, false)
      }
      return next(e)
    }
    // Typed on the other device, as neither Talk nor Super Voice's shortcut
    // reaches it: the talk this session was having ends, so its reply stays
    // silent and no microphone opens after it.
    if (e.origin.kind === 'bridge') {
      readTitleAgain()
      await promptWasSpoken($, e.text, false)
      lastPrompt = e.text
      isTurnSpoken = false
      await setArmed($, false)
      return next(e)
    }
    // Enter before the countdown ended: the prompt is the user's, and still
    // spoken, so the talk goes on after the reply. Sent while Claude works,
    // it is delivered into that turn, whose reply answers it.
    if (phase === 'countdown' || phase === 'held') {
      await stopCountdown($)
    }
    // Spoken when it holds Talk's words, or ones the user dictated with Super
    // Voice's shortcut. The user may have renamed the session since the last
    // prompt.
    readTitleAgain()
    const told = await tellPrompt($, e.text, undefined, talked)
    talked = undefined
    if (told.answered !== undefined) {
      // Said aloud, it asked Super Voice itself, as "say that again" asks for
      // the last reply, which it reads: Claude never sees it.
      return { drop: told.answered }
    }
    const isSpoken = told.isSpoken
    lastPrompt = e.text
    isTurnSpoken = isSpoken
    await setArmed($, false)
    const isNoted = isSpoken && !told.isMuted
    return next(isNoted ? { ...e, context: [...(e.context ?? []), SPOKEN_NOTE] } : e)
  })

  // A speaker under each block of Claude's replies reads that block aloud
  // again. On the terminal it takes a click, in the fullscreen layout.
  on('ui.render', { component: 'AssistantMessage' }, async ($, e, next) => {
    const row = await next(e)
    const { text, isSummary } = e.props
    if (isSummary || !text.trim()) {
      return row
    }
    const { Box, Button } = $.ui.resolve(e)
    // Blocks of one message share its id; their text tells them apart.
    const key = `read-again-${e.requestId}-${text.length}`
    const isReading = (await read($, readingAgain)) === key
    return (
      <Box flexDirection="column">
        {row}
        <Button
          key={key}
          // Both glyphs are emoji two columns wide: a narrower stop left only
          // half of what the terminal draws to click.
          label={isReading ? '\u{1F507}' : '\u{1F50A}'}
          plain
          dimColor={!isReading}
          onPress={() => void readAgain($, key, text)}
        />
      </Box>
    )
  })

  on('ui.render', { component: 'AbovePrompt' }, async ($, e, next) => {
    // The user turned Talk off on the Assistants page: nothing here, and the
    // 0 key types a 0. A dictated prompt's countdown still shows, as it sends
    // the prompt by itself, and so does the note that it waits for Enter.
    const state = await read($, talk)
    const isAboutSending = state.phase === 'countdown' || state.phase === 'held'
    if (e.props.hasSurvey || (!(await read($, showsTalk)) && !isAboutSending)) {
      return next(e)
    }
    const { Box, Button, Text } = $.ui.resolve(e)
    if (state.phase === 'recording') {
      return (
        <Box>
          <Text dimColor>Listening. </Text>
          <Button
            key="stop-listening"
            label="Stop listening"
            hotkey="0"
            plain
            onPress={() => void stopListening($)}
          />
        </Box>
      )
    }
    if (state.phase === 'transcribing') {
      return <Text dimColor>Transcribing.</Text>
    }
    if (state.phase === 'countdown') {
      const stopsClaude = await read($, claudeWorking)
      return (
        <Text dimColor>
          Sending in {state.secondsLeft} s{stopsClaude ? ', and stopping Claude' : ''}. Press
          Enter to send now, or edit to stop.
        </Text>
      )
    }
    if (state.phase === 'held') {
      return <Text dimColor>After a stop, press Enter to send.</Text>
    }
    if (state.phase === 'editing') {
      return <Text dimColor>Press Enter to answer Claude.</Text>
    }
    const isListening = await read($, claudeListening)
    if (await read($, speaking)) {
      const talksAfter = isListening || (await read($, opensMicAfter))
      return (
        <Button
          key="stop-speaking"
          label={talksAfter ? 'Stop and talk' : 'Stop speaking'}
          hotkey="0"
          plain
          onPress={() => void pressStopSpeaking($)}
        />
      )
    }
    if (isListening) {
      return (
        <Box>
          <Text dimColor>Listening. </Text>
          <Button
            key="stop-claudes-listening"
            label="Stop listening"
            hotkey="0"
            plain
            onPress={() => void stopClaudesListening($)}
          />
        </Box>
      )
    }
    return (
      <Button
        key="talk"
        label="Talk"
        hotkey="0"
        plain
        onPress={() => void startTalk($)}
      />
    )
  })
}
