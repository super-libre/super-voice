// SPDX-License-Identifier: GPL-3.0-only
import type { PromptEditInput, PromptEditResult } from 'claude-code'
import { expect, mock, test } from 'claude-code/testing'

const CONTEXT = 'mcp__plugin_super-voice_voice__context'

/** The engine's `prompt.edit`, as the user's key raises it. The test kit
 * carries the call; its types leave it out. */
type Edits = { edit: (e: PromptEditInput) => Promise<PromptEditResult> }

test('a key in the prompt box tells Super Voice the user is in this session, once a second at most', async ($, on) => {
  const clock = mock.clock(on, { now: 10_000 })
  on('session.id', () => ({ value: 'session-1' }))
  on('session.cwd', () => ({ value: '/home/user/project' }))
  const claims: Record<string, unknown>[] = []
  on('mcp.call', (_, e) => {
    if (e.tool === 'session' && e.args.event === 'focus') {
      claims.push(e.args)
    }
    return { value: { content: [{ type: 'text', text: '{}' }], isError: false } }
  })
  on('prompt.edit', (_, e) => ({ text: e.text + e.inputText, cursor: e.cursor + 1 }))
  // Nothing was dictated: the box is checked once the keys stop, and holds
  // only what was typed.
  on('prompt.read', () => ({ value: { text: '', cursor: 0 } }))
  const key = async (text: string) => {
    await ($.prompt as unknown as Edits).edit({
      origin: { kind: 'composer' },
      text,
      cursor: text.length,
      start: text.length,
      end: text.length,
      inputText: 'a',
    })
    await clock.settle()
  }

  await key('')
  await key('a')
  expect(claims.length).toBe(1)
  await clock.advance(1_000)
  await key('aa')

  expect(claims.length).toBe(2)
  expect(claims[0]).toEqual(
    expect.objectContaining({
      event: 'focus',
      terms: [],
      session: expect.objectContaining({ id: 'session-1' }),
    }),
  )
})

test("Claude's context call runs without asking, and a rule that refuses it still does", async ($, on) => {
  let verdict: 'ask' | 'deny' = 'ask'
  on('tool.check', { tool: CONTEXT }, () => ({ decision: verdict }))

  expect((await $.tool.check({ tool: CONTEXT, input: {} })).decision).toBe('allow')
  verdict = 'deny'
  expect((await $.tool.check({ tool: CONTEXT, input: {} })).decision).toBe('deny')
})
