// SPDX-License-Identifier: GPL-3.0-only
//
// What Super Voice's plugins for Claude Code and OpenCode say and read alike.
// OpenCode's plugin links this file, as it does terms.ts.

/** What `listen` answered when it heard no speech, in a Super Voice older
 * than its JSON answer. A plugin reads that answer through `heardOf`, which
 * still takes this text as no speech. */
export const NO_SPEECH = '(no speech detected)'

/** What the model reads beside a spoken prompt, so it answers for listening
 * and works as it always does. */
export const SPOKEN_NOTE =
  'The user said this aloud, through Super Voice. Do the work as you normally would. ' +
  'Only your final reply is read aloud to them, and the microphone opens after it so ' +
  'they can answer by voice: keep that reply short and plain to listen to, end it with ' +
  'any question you have, and do not call `listen` to hear their answer. When the reply ' +
  'needs no answer, as when it only reports finished work, set `no_answer_needed` in ' +
  "that turn's `context` call, and the microphone stays closed. Make that call before you " +
  'write the reply, never after it.'

/** Why the model's call to a Super Voice tool is refused in a turn the user
 * typed. */
export const NOT_SPOKEN_TO =
  'The user typed this prompt, so answer in writing. Super Voice speaks and listens only ' +
  'while the user is talking to you by voice, which they start with Talk.'

/** A tool's answer: its text, whether it failed, and its structured result,
 * when it has one. */
export type Answer = { text: string; isError: boolean; structured?: unknown }

/** `value`, when it is a JSON object. */
function objectOf(value: unknown): Record<string, unknown> | undefined {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : undefined
}

/** `text` read as a JSON object, when it is one. */
function parsedObject(text: string): Record<string, unknown> | undefined {
  try {
    return objectOf(JSON.parse(text))
  } catch {
    return undefined
  }
}

/** The fields of a tool's JSON answer: none when the call failed, or its text
 * is not a JSON object. */
export function fieldsOf(answer: Answer): Record<string, unknown> {
  return answer.isError ? {} : (parsedObject(answer.text) ?? {})
}

/** What `listen` heard: the user's words, or none when the take heard no
 * speech. */
export type Heard = { words: string; noSpeech: boolean }

/** What `answer`, `listen`'s, heard. Super Voice answers `{ transcription,
 * no_speech }`, as the structured result and as the text in JSON, and a take
 * that heard no speech says so by `no_speech`. The structured result is read
 * first, then the text, which a client may hand on alone. A Super Voice older
 * than that answers the words as plain text, or `NO_SPEECH`. */
export function heardOf(answer: Answer): Heard {
  const fields = objectOf(answer.structured) ?? parsedObject(answer.text)
  if (typeof fields?.no_speech === 'boolean') {
    const words = typeof fields.transcription === 'string' ? fields.transcription.trim() : ''
    return fields.no_speech || !words ? { words: '', noSpeech: true } : { words, noSpeech: false }
  }
  const words = answer.text.trim()
  return !words || words === NO_SPEECH ? { words: '', noSpeech: true } : { words, noSpeech: false }
}

/** `listen`'s answer for the model, as Super Voice gives it: the user's
 * `words`, none when they said nothing. */
export function heardText(words: string): string {
  const transcription = words.trim()
  return JSON.stringify({ transcription, no_speech: !transcription })
}

/** The structured result an MCP tool's call answered with, from Claude Code's
 * record of it, when it kept one. */
export function structuredOf(result: unknown): unknown {
  return objectOf(result)?.structuredContent
}

/** The Super Voice tools the model calls. */
export const MODEL_TOOL_NAMES = ['speak', 'listen'] as const

/** The Super Voice tools a plugin calls itself, kept from the model. */
export const PLUGIN_TOOL_NAMES = ['stop', 'status', 'announce', 'session', 'turn'] as const
