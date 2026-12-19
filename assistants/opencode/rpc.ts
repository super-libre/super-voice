// SPDX-License-Identifier: GPL-3.0-only
//
// What the TUI part asks of the server part, which holds the connection to
// Super Voice: the two run in separate processes.

import { Rpc } from '@opencode/plugin/rpc'

/** A call about one session, by its id. */
export type SessionInput = { sessionID: string }
/** `read`'s input: the session, and how far back from its last reply. */
export type ReadInput = SessionInput & { back: number }
/** What Talk heard, whether it heard no speech, or why it failed. */
export type Heard = { text?: string; noSpeech?: boolean; error?: string }
/** What a call that answers nothing on success came to: why it failed. */
export type Outcome = { error?: string }
/** A dictation for a session's prompt, by its id. */
export type DictationInput = { id: string }
/** What a dictation comes to: its words, when this TUI is the first to ask,
 * and whether the user lets a prompt dictated into it send by itself. */
export type Dictation = { text?: string; autosend?: boolean }
/** Whether the TUI put a dictation in the session's prompt. */
export type PlacedInput = { id: string; sessionID: string; placed: boolean }
/** The session's prompt, not sent yet. */
export type DraftInput = { sessionID: string; text: string }
/** Whether a prompt not sent yet holds what the user just dictated with
 * Super Voice's shortcut, and when the dictation asked Super Voice itself, as
 * "say that again" does, what it did. */
export type Drafted = { dictated: boolean; answered?: string }
/** What this session's speech is doing, whether its turn under way was
 * spoken, whether the user shows Talk, whether they let a prompt dictated
 * into it send by itself, and when its last reply began to be read aloud,
 * while the microphone is to open after it. */
export type Status = {
  speaking: boolean
  conversation: boolean
  talk: boolean
  autosend?: boolean
  replied?: number
}

const session = {
  type: 'object',
  properties: { sessionID: { type: 'string' } },
  required: ['sessionID'],
  additionalProperties: false,
} as const

export const Voice = Rpc.define({
  id: 'super-voice',
  methods: {
    /** Record the user until they stop talking: what they said, or why not. */
    talk: {
      input: session,
      output: {
        type: 'object',
        properties: {
          text: { type: 'string' },
          noSpeech: { type: 'boolean' },
          error: { type: 'string' },
        },
        additionalProperties: false,
      },
    },
    /** Read one of the session's replies aloud again, counted back from the
     * last one, 0: nothing, or why not. */
    read: {
      input: {
        type: 'object',
        properties: {
          sessionID: { type: 'string' },
          back: { type: 'integer', minimum: 0, maximum: 9 },
        },
        required: ['sessionID', 'back'],
        additionalProperties: false,
      },
      output: {
        type: 'object',
        properties: { error: { type: 'string' } },
        additionalProperties: false,
      },
    },
    /** Stop the session's own speech, and end its recording. */
    stop: { input: session, output: { type: 'object', additionalProperties: false } },
    /** Tell Super Voice the user is in the session, with the names and terms
     * of its last prompt and reply: a dictation they start with Super
     * Voice's shortcut now is heard with them, and is this session's. */
    focus: { input: session, output: { type: 'object', additionalProperties: false } },
    /** Take a dictation for the prompt of the session the `dictation` event
     * named: its words, for the first TUI that asks, and nothing for any
     * other; and whether the user lets it send by itself. */
    dictation: {
      input: {
        type: 'object',
        properties: { id: { type: 'string' } },
        required: ['id'],
        additionalProperties: false,
      },
      output: {
        type: 'object',
        properties: { text: { type: 'string' }, autosend: { type: 'boolean' } },
        additionalProperties: false,
      },
    },
    /** Whether the session's prompt, not sent yet, holds what the user just
     * dictated with Super Voice's shortcut: the TUI part then sends it by
     * itself, as spoken. A match uses the dictation up, and the session's
     * next prompt is spoken when it holds these words. */
    draft: {
      input: {
        type: 'object',
        properties: { sessionID: { type: 'string' }, text: { type: 'string' } },
        required: ['sessionID', 'text'],
        additionalProperties: false,
      },
      output: {
        type: 'object',
        properties: { dictated: { type: 'boolean' }, answered: { type: 'string' } },
        required: ['dictated'],
        additionalProperties: false,
      },
    },
    /** Say whether the dictation is in the session's prompt. Super Voice
     * types one that is not. */
    placed: {
      input: {
        type: 'object',
        properties: { id: { type: 'string' }, sessionID: { type: 'string' }, placed: { type: 'boolean' } },
        required: ['id', 'sessionID', 'placed'],
        additionalProperties: false,
      },
      output: { type: 'object', additionalProperties: false },
    },
    /** Whether the session's speech plays, whether its turn under way was
     * spoken, whether the user shows Talk, whether they let a prompt
     * dictated into it send by itself, and when its last reply began to be
     * read aloud, in milliseconds since the epoch, while the microphone is to
     * open after it: the `replied` event says so too, but one sent while
     * OpenCode's background service restarts under a TUI never reaches it. */
    status: {
      input: session,
      output: {
        type: 'object',
        properties: {
          speaking: { type: 'boolean' },
          conversation: { type: 'boolean' },
          talk: { type: 'boolean' },
          autosend: { type: 'boolean' },
          replied: { type: 'number' },
        },
        required: ['speaking', 'conversation', 'talk'],
        additionalProperties: false,
      },
    },
  },
  events: {
    /** The user dictated into a session with Super Voice's shortcut: the TUI
     * that shows it takes the words with `dictation` and puts them in its
     * prompt. */
    dictation: {
      schema: {
        type: 'object',
        properties: { id: { type: 'string' }, sessionID: { type: 'string' } },
        required: ['id', 'sessionID'],
        additionalProperties: false,
      },
    },
    /** A spoken prompt's reply is being read aloud: the microphone opens
     * once it has been. */
    replied: {
      schema: {
        type: 'object',
        properties: { sessionID: { type: 'string' } },
        required: ['sessionID'],
        additionalProperties: false,
      },
    },
  },
})
