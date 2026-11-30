// SPDX-License-Identifier: GPL-3.0-only
//
// The session's title, as Claude Code shows it. The plugin sends it to Super
// Voice as the session's `name`, so the Assistants page and the daemon's log
// name the session by it instead of by its folder.
//
// NOT A PUBLIC API. Claude Code's plugin API can set a session's title but
// not read it, so this reads Claude Code's own storage, which may change in
// any release. What it relies on:
//
// 1. The session's transcript, `transcriptPath` of `$.session.info()`:
//    `~/.claude/projects/<project>/<session id>.jsonl`, <project> being the
//    project's path with each `/` turned into `-`.
// 2. Beside it, a folder of the same name, `<session id>/`, which holds
//    `custom-title.json`, `{"customTitle": text, "by", "at"}`, once the user
//    names the session, as with `/rename`.
// 3. In the transcript, `{"type": "custom-title", "customTitle": text}` rows
//    for the user's title and `{"type": "ai-title", "aiTitle": text}` rows for
//    one Claude Code made itself. Both are written again as the session goes
//    on, so the latest are near the transcript's end.
//
// Whatever is missing or unreadable is no title, and never an error: the
// session is then named by its folder, as before.

import type { EngineInterface } from 'claude-code'

/** How much of the transcript's end is read for a title: a live session's
 * latest are within it. */
export const TAIL_BYTES = 256 * 1024
/** How much is read when that holds none, as the end of a session whose
 * last turns were long may not: just under the 4 MiB one read may answer. */
export const WIDE_TAIL_BYTES = 4_000_000
/** The longest title sent. The daemon cuts what is longer anyway. */
const MAX_TITLE_CHARS = 200
const TRANSCRIPT_SUFFIX = '.jsonl'

/** `value` as a title: one line, trimmed, of a bounded length; nothing when
 * it is not text, or blank. */
function asTitle(value: unknown): string | undefined {
  if (typeof value !== 'string') {
    return undefined
  }
  const title = value.replace(/\s+/g, ' ').trim().slice(0, MAX_TITLE_CHARS)
  return title || undefined
}

/** The title in `text`, a `custom-title.json`'s contents. */
export function customTitleOf(text: string): string | undefined {
  try {
    return asTitle((JSON.parse(text) as { customTitle?: unknown } | null)?.customTitle)
  } catch {
    return undefined
  }
}

/** The title `tail`, the end of a transcript, gives the session: its last
 * `custom-title` row's, the user's own, else its last `ai-title` row's. A
 * first line cut by where the read began does not parse, and is passed by. */
export function titleInTail(tail: string): string | undefined {
  let made: string | undefined
  const lines = tail.split('\n')
  for (let at = lines.length - 1; at >= 0; at--) {
    const line = lines[at] ?? ''
    // Cheap before parsing: most rows are messages, some of them long.
    if (!line.includes('-title"')) {
      continue
    }
    let row: { type?: unknown; customTitle?: unknown; aiTitle?: unknown }
    try {
      row = JSON.parse(line)
    } catch {
      continue
    }
    if (row?.type === 'custom-title') {
      const title = asTitle(row.customTitle)
      if (title !== undefined) {
        return title
      }
    } else if (row?.type === 'ai-title' && made === undefined) {
      made = asTitle(row.aiTitle)
    }
  }
  return made
}

/** This session's title, as Claude Code shows it, read from Claude Code's
 * own storage: `custom-title.json` first, then the transcript's end.
 * Nothing when it has none, or it cannot be read. Never rejects. */
export async function readTitle($: EngineInterface): Promise<string | undefined> {
  try {
    const { transcriptPath } = await $.session.info()
    if (!transcriptPath.endsWith(TRANSCRIPT_SUFFIX)) {
      return undefined
    }
    const folder = transcriptPath.slice(0, -TRANSCRIPT_SUFFIX.length)
    const custom = await $.fs
      .read(`${folder}/custom-title.json`)
      .then(customTitleOf, () => undefined)
    if (custom !== undefined) {
      return custom
    }
    const { size } = await $.fs.stat(transcriptPath)
    for (const window of [TAIL_BYTES, WIDE_TAIL_BYTES]) {
      const offset = Math.max(0, size - window)
      const length = size - offset
      const found =
        length > 0 ? titleInTail(await $.fs.read(transcriptPath, { offset, length })) : undefined
      // A window that took the whole file leaves nothing to look wider for.
      if (found !== undefined || offset === 0) {
        return found
      }
    }
    return undefined
  } catch {
    return undefined
  }
}
