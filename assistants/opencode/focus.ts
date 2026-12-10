// SPDX-License-Identifier: GPL-3.0-only
//
// When the TUI part tells Super Voice the user is in a session: as they type
// in its prompt, and as they come back to OpenCode's terminal. A dictation
// they start with Super Voice's shortcut while the claim holds is heard with
// that session's context, and only that session sends it as spoken.

/** How often a key in the prompt tells Super Voice the user is in the
 * session, at most, but for a space. Super Voice holds each claim for 10
 * seconds, so it holds while the user types. */
export const FOCUS_EVERY_MS = 1_000

/** A key as OpenCode's renderer gives it. */
export type Key = { name: string; sequence?: string; ctrl?: boolean; meta?: boolean; super?: boolean }

/** Whether `key` types a space. Super Voice may have typed it to find the
 * session a dictation is for, and erases it only when the session answers,
 * so it is told at once. */
export function isSpace(key: Key): boolean {
  return (key.name === 'space' || key.sequence === ' ') && !key.ctrl && !key.meta && !key.super
}

/** When to tell Super Voice the user is in a session. */
export class FocusClaims {
  private last: { sessionID: string; at: number } | undefined

  /** Whether to tell Super Voice, at `now`, the user is in `sessionID`, and
   * if so, note that it was told: at once when `atOnce`, as for a space or the
   * terminal coming back into focus, or when it last told of another session;
   * otherwise once a second at most. */
  due(sessionID: string, now: number, atOnce: boolean): boolean {
    const last = this.last
    if (!atOnce && last?.sessionID === sessionID && now - last.at < FOCUS_EVERY_MS) {
      return false
    }
    this.last = { sessionID, at: now }
    return true
  }
}
