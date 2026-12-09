// SPDX-License-Identifier: GPL-3.0-only
import { expect, test } from 'claude-code/testing'

import { MAX_TERMS, focusArgs, pickTerms, talkArgs } from './terms'

test('a reply gives the names and terms the user may say back', () => {
  const reply = [
    'I moved the check into `handle_record_internal` and renamed',
    '~/super-libre/super-voice/assistants/claude-code/hooks/register.tsx to keep',
    'Claude Code and the Antigravity CLI apart. The voxtral-mini-3b model takes',
    'a context, and so does the OpenAI backend; see https://example.com/docs.',
    '',
    '```rust',
    'let ignored = codeBlockOnly();',
    '```',
    'Then run just ci. It passed.',
  ].join('\n')
  expect(pickTerms(reply)).toEqual([
    'handle_record_internal',
    'register.tsx',
    'Claude Code',
    'Antigravity',
    'CLI',
    'voxtral-mini-3b',
    'OpenAI',
  ])
})

test('a sentence that starts with a capital is not a name', () => {
  expect(pickTerms('Moved it. Done for now, OK?')).toEqual([])
})

test('a quote that starts with a capital is not a name', () => {
  expect(pickTerms('Did the log show "This dictation is for a session"?')).toEqual([])
  expect(pickTerms('Say “Okay” and then "Super Voice" again.')).toEqual(['Super Voice'])
})

test('an id a machine made is not a term', () => {
  expect(
    pickTerms(
      'utterance utt_2e521e8a-8f6a-4180-b789-edc26bc5e051 at 7c52e7513, from voxtral-mini-3b and agyCli',
    ),
  ).toEqual(['voxtral-mini-3b', 'agyCli'])
})

test('a term comes once, and the list stops at its limit', () => {
  expect(pickTerms('`agy` and agyCli, then `AGY` and agyCli')).toEqual(['agy', 'agyCli'])
  const many = Array.from({ length: MAX_TERMS + 10 }, (_, n) => `fieldName${n}`).join(' ')
  expect(pickTerms(many).length).toBe(MAX_TERMS)
})

test('the claim that the user is in the session carries the conversation\'s terms', () => {
  expect(focusArgs('', '')).toEqual({ event: 'focus', terms: [] })
  expect(focusArgs('Rename agyCli.', 'Renamed it to agyHooks.')).toEqual({
    event: 'focus',
    terms: ['agyHooks', 'agyCli'],
  })
})

test("Talk's listen is the user's asking, with the conversation's terms when it has any", () => {
  expect(talkArgs('', '')).toEqual({ asked: true })
  expect(talkArgs('Rename agyCli.', 'Renamed it to agyHooks.')).toEqual({
    asked: true,
    context: { vocabulary: ['agyHooks', 'agyCli'] },
  })
})
