// SPDX-License-Identifier: GPL-3.0-only
import { expect, test } from 'claude-code/testing'

import { NO_SPEECH, heardOf, structuredOf } from './voice'

test("listen's no speech is read from its code, in its structured result or its text", () => {
  const noSpeech = { transcription: '', no_speech: true }
  expect(heardOf({ text: NO_SPEECH, isError: false, structured: noSpeech })).toEqual({
    words: '',
    noSpeech: true,
  })
  // A client that hands on the structured result as the text.
  expect(heardOf({ text: JSON.stringify(noSpeech), isError: false })).toEqual({
    words: '',
    noSpeech: true,
  })
  const said = { transcription: ' Fix the bug. ', no_speech: false }
  expect(heardOf({ text: 'Fix the bug.', isError: false, structured: said })).toEqual({
    words: 'Fix the bug.',
    noSpeech: false,
  })
  expect(heardOf({ text: JSON.stringify(said), isError: false })).toEqual({
    words: 'Fix the bug.',
    noSpeech: false,
  })
})

test('an older Super Voice says no speech only with its text', () => {
  expect(heardOf({ text: NO_SPEECH, isError: false })).toEqual({ words: '', noSpeech: true })
  expect(heardOf({ text: '  ', isError: false })).toEqual({ words: '', noSpeech: true })
  expect(heardOf({ text: 'Fix the bug.', isError: false })).toEqual({
    words: 'Fix the bug.',
    noSpeech: false,
  })
})

test("a tool's structured result is found in Claude Code's record of the call", () => {
  expect(structuredOf({ content: [], structuredContent: { no_speech: true } })).toEqual({
    no_speech: true,
  })
  expect(structuredOf('Fix the bug.')).toBeUndefined()
  expect(structuredOf(undefined)).toBeUndefined()
})
