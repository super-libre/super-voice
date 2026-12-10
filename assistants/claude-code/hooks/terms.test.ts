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

test('a list item, a quote, a table cell or a label starts a sentence', () => {
  const reply = [
    '- When a session claims the focus, the app shows it.',
    '* The row says who.',
    '+ It keeps the name Super Voice gave it.',
    '> What the user sees is the same.',
    '1. Full icons in the panel.',
    '2) The warning shows once.',
    '- [x] Applet done.',
    '',
    '| Full | Icons |',
    '|------|-------|',
    '| The applet | It shows |',
    '',
    '**Warning:** the dialog opens.',
    '- **Permission** shows when a key is missing.',
    '- **Full**: every icon. **Applet**: the panel item.',
  ].join('\n')
  expect(pickTerms(reply)).toEqual(['Super Voice'])
})

test("a run that starts a sentence loses its first word, and keeps what's still a name", () => {
  expect(pickTerms('What Super Voice hears is plain.')).toEqual(['Super Voice'])
  expect(pickTerms('## What Super Voice shows')).toEqual(['Super Voice'])
  expect(pickTerms('Renamed Claude Code hooks.')).toEqual(['Claude Code'])
  expect(pickTerms('Show Who opens it.')).toEqual([])
  // Unless the text capitalizes that word mid-sentence too.
  expect(pickTerms('Claude Code reads it, as the Claude Code plugin does.')).toEqual(['Claude Code'])
})

test('a heading or label in Title Case is left out', () => {
  expect(pickTerms('### Show Who Is Talking To\nIt lists the sessions.')).toEqual([])
  expect(pickTerms('- **Permission Warning**: when a key is missing.')).toEqual([])
  // A name in it is picked where the text says it.
  expect(pickTerms('## Connect Claude Code\nOpen the page and connect Claude Code.')).toEqual([
    'Claude Code',
  ])
})

test('words the text also writes in lower case are not a name', () => {
  expect(pickTerms('The **Talking To** row lists who is talking to Super Voice.')).toEqual([
    'Super Voice',
  ])
  expect(pickTerms('A warning shows, and the Warning row says why.')).toEqual([])
})

test("a reply's headings, lists and labels give its names, not its common words", () => {
  const reply = [
    '## What Super Voice shows',
    '',
    '### Show Who Is Talking To',
    '',
    'The applet shows who is talking to the user, from the GPUI app.',
    '',
    '- When a session claims the focus, the app shows it.',
    '- The row keeps the Claude Code session name.',
    '- It reads the `assistant-sessions` branch.',
    '',
    '| Full | Icons |',
    '|------|-------|',
    '| The applet | It shows |',
    '',
    '**Warning:** the permission dialog opens.',
    '- **Permission Warning** — shown when a key is missing.',
    '- **Full**: every icon. **Applet**: the panel item.',
    '',
    'The **Talking To** row lists sessions. Show who is talking in the warning row.',
  ].join('\n')
  expect(pickTerms(reply)).toEqual(['assistant-sessions', 'Super Voice', 'GPUI', 'Claude Code'])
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
