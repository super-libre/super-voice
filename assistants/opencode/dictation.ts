// SPDX-License-Identifier: GPL-3.0-only
//
// How the TUI part puts a dictation in a session's prompt: at the cursor, as
// typing it would, spaced from the words on either side, which stay.

/** What to insert at the cursor of a prompt that holds `before` the cursor
 * and `after` it, for the dictated `words`: a space before them when they
 * would touch the word before, and one after when they would touch the word
 * after. */
export function spacedAt(before: string, after: string, words: string): string {
  const lead = before && !/\s$/.test(before) ? ' ' : ''
  const trail = after && !/^\s/.test(after) ? ' ' : ''
  return `${lead}${words}${trail}`
}
