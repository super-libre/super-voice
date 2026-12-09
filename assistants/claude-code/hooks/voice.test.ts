// SPDX-License-Identifier: GPL-3.0-only
import { expect, test } from 'claude-code/testing'

import { NO_SPEECH, heardOf, heardText, structuredOf } from './voice'

test("listen's no speech is read from its code, in its structured result or its text", () => {
  const noSpeech = { transcription: '', no_speech: true }
  expect(heardOf({ text: JSON.stringify(noSpeech), isError: false, structured: noSpeech })).toEqual({
    words: '',
    noSpeech: true,
  })
  // A client that hands on the text alone.
  expect(heardOf({ text: JSON.stringify(noSpeech), isError: false })).toEqual({
    words: '',
    noSpeech: true,
  })
  expect(heardOf({ text: '{"no_speech": true}', isError: false })).toEqual({
    words: '',
    noSpeech: true,
  })
  const said = { transcription: ' Fix the bug. ', no_speech: false }
  expect(heardOf({ text: JSON.stringify(said), isError: false, structured: said })).toEqual({
    words: 'Fix the bug.',
    noSpeech: false,
  })
  expect(heardOf({ text: JSON.stringify(said), isError: false })).toEqual({
    words: 'Fix the bug.',
    noSpeech: false,
  })
})

test('an older Super Voice answers plain words, and says no speech only with its text', () => {
  expect(heardOf({ text: NO_SPEECH, isError: false })).toEqual({ words: '', noSpeech: true })
  expect(heardOf({ text: '  ', isError: false })).toEqual({ words: '', noSpeech: true })
  expect(heardOf({ text: 'Fix the bug.', isError: false })).toEqual({
    words: 'Fix the bug.',
    noSpeech: false,
  })
})

test("the box Claude's listen sends is answered in Super Voice's JSON", () => {
  expect(heardText(' Fix "the" bug.\n')).toBe('{"transcription":"Fix \\"the\\" bug.","no_speech":false}')
  expect(heardText('  ')).toBe('{"transcription":"","no_speech":true}')
  expect(heardOf({ text: heardText('Fix the bug.'), isError: false })).toEqual({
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
