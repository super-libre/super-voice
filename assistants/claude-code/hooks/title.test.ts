// SPDX-License-Identifier: GPL-3.0-only
// Reading the title from Claude Code's storage, through the plugin's own `$`,
// is tested in register.test.ts.
import { expect, test } from 'claude-code/testing'

import { customTitleOf, titleInTail } from './title'

const row = (fields: Record<string, unknown>) => JSON.stringify(fields)

test("the user's title comes from custom-title.json, one line and trimmed", () => {
  expect(
    customTitleOf('{"customTitle":"Super Voice macOS","by":"user","at":"2026-11-25T08:33:14.231Z"}'),
  ).toBe('Super Voice macOS')
  expect(customTitleOf('{"customTitle":"  Two\\nlines  "}')).toBe('Two lines')
  expect(customTitleOf('{"customTitle":"   "}')).toBeUndefined()
  expect(customTitleOf('{"customTitle":7}')).toBeUndefined()
  expect(customTitleOf('null')).toBeUndefined()
  expect(customTitleOf('not JSON')).toBeUndefined()
})

test("the transcript's last title wins, the user's over one Claude Code made", () => {
  const tail = [
    // Cut by where the read began.
    'Title","sessionId":"s1"}',
    row({ type: 'custom-title', customTitle: 'Old name', sessionId: 's1' }),
    row({ type: 'ai-title', aiTitle: 'Made up', sessionId: 's1' }),
    row({ type: 'user', message: { content: 'what about "custom-title"?' } }),
    row({ type: 'custom-title', customTitle: 'Super Voice macOS', sessionId: 's1' }),
    row({ type: 'ai-title', aiTitle: 'Made up later', sessionId: 's1' }),
    '',
  ].join('\n')
  expect(titleInTail(tail)).toBe('Super Voice macOS')

  const made = [
    row({ type: 'ai-title', aiTitle: 'First guess', sessionId: 's1' }),
    row({ type: 'ai-title', aiTitle: 'CLI command and shortcut', sessionId: 's1' }),
  ].join('\n')
  expect(titleInTail(made)).toBe('CLI command and shortcut')
  expect(titleInTail(row({ type: 'user', message: { content: 'hi' } }))).toBeUndefined()
  expect(titleInTail('')).toBeUndefined()
})
