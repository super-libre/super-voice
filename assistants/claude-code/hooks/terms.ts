// SPDX-License-Identifier: GPL-3.0-only
//
// The terms Talk sends with its `listen` call, so Super Voice hears the names
// of the conversation the user is answering, and the ones the plugin sends as
// the user types, so a dictation they start in this session hears them too.
// Super Voice adds them to the user's own context for that one take.

/** The most terms one take adds. */
export const MAX_TERMS = 50
/** The longest term worth sending: anything longer is not said aloud. */
const MAX_TERM_CHARS = 64

/** All-caps words that are words, not names. */
const NOT_ACRONYMS = new Set(['OK', 'TODO', 'NOTE'])

/**
 * The arguments of Talk's `listen` call, after the conversation's last
 * `prompt` and `reply`: no question, so it records until the user stops
 * talking; asked for by the user, so a typed turn does not refuse it; and
 * the names and terms of the conversation, so Super Voice hears them.
 */
export function talkArgs(prompt: string, reply: string): Record<string, unknown> {
  const vocabulary = pickTerms(`${reply}\n${prompt}`)
  return { asked: true, ...(vocabulary.length > 0 ? { context: { vocabulary } } : {}) }
}

/**
 * The arguments of the `session` call that says the user is in this session,
 * as they type in its prompt box, after the conversation's last `prompt` and
 * `reply`: with the names and terms of the conversation, so a dictation they
 * start now hears them.
 */
export function focusArgs(prompt: string, reply: string): Record<string, unknown> {
  return { event: 'focus', terms: pickTerms(`${reply}\n${prompt}`) }
}

/**
 * The names and terms the user may say next, picked from `text`, the last
 * reply and prompt: what was quoted as code, file and folder names,
 * identifiers, acronyms and names. In the order they first appear, without
 * repeats, and at most {@link MAX_TERMS}.
 */
export function pickTerms(text: string): string[] {
  const terms: string[] = []
  const seen = new Set<string>()
  const add = (term: string) => {
    if (
      terms.length >= MAX_TERMS ||
      term.length < 2 ||
      term.length > MAX_TERM_CHARS ||
      isGenerated(term)
    ) {
      return
    }
    const key = term.toLowerCase()
    if (!seen.has(key)) {
      seen.add(key)
      terms.push(term)
    }
  }
  // A code block is code to read, not words to say.
  const prose = text.replace(/```[\s\S]*?```/g, '\n')
  // What was quoted as code is named exactly, so it comes first.
  for (const [, span] of prose.matchAll(/`([^`\n]+)`/g)) {
    const quoted = span.trim()
    add(isPath(quoted) ? lastPart(quoted) : quoted)
  }
  const { picked, plain, midSentence } = scan(prose.replace(/`[^`\n]+`/g, ' '))
  for (const item of picked) {
    const term = typeof item === 'string' ? item : nameOf(item, plain, midSentence)
    if (term) {
      add(term)
    }
  }
  return terms
}

// A run of capitalized words is one name: "Claude Code". But a common word
// is capitalized too, for where it stands, and a name is told from it by
// that:
//
// 1. A sentence starts at the start of the text; after ".", "!", "?" or ":";
//    after a blank line, a rule, a heading or a table row; at a line that opens with
//    a list, quote or heading marker; in each table cell; and at a bold label
//    that opens a line ("**Warning:**"), and after it. A line with no marker
//    goes on with the sentence of the line before, as wrapped text does.
// 2. A run that starts a sentence loses its first word, unless the text
//    capitalizes that word mid-sentence elsewhere: "What Super Voice" is
//    "Super Voice". One word left is a name only if the text capitalizes it
//    mid-sentence too: "Show Who" is nothing. And "Claude Code" stays whole
//    when the text says "Claude" mid-sentence elsewhere.
// 3. A heading or label in Title Case, two or more words all capitalized, is
//    capitalized for its form, so its runs are left out: "Show Who Is
//    Talking". A name in it is picked where the text uses it.
// 4. A run whose every word the text also uses in lower case is common
//    words, not a name: "Who", "Talking To", "Warning". This needs no list
//    of words, so it holds in any language.
// 5. A quote is a name of its own, apart from the words before it, but one
//    capitalized word quoted is not a name, as a sentence's first is not.

/** Where a run of capitalized words stands, which says what its capitals
 * mean: mid-sentence, at a sentence's start, at a quote's, or in a heading
 * or label in Title Case. */
type Stands = 'prose' | 'sentence' | 'quote' | 'title'

interface Run {
  words: string[]
  stands: Stands
}

/** What the prose holds: its terms and runs, in order; the words it uses in
 * lower case; and the words it capitalizes mid-sentence, in a run that
 * starts no sentence, quote or heading. */
interface Scan {
  picked: (string | Run)[]
  plain: Set<string>
  midSentence: Set<string>
}

/** List, quote and task markers that open a line: "- ", "* ", "> ", "1. ",
 * "2) ", "[x] ", one or more. */
const LINE_MARKERS = /^\s*(?:(?:[-*+•>]|\d+[.)]|\[[ xX]\])\s+)+/u
const HEADING = /^\s*#{1,6}\s+/
/** A bold span that opens a line, as a label: "**Warning:**". */
const BOLD_LABEL = /^(\*\*|__)(.+?)\1:?/

function scan(prose: string): Scan {
  const found: Scan = { picked: [], plain: new Set(), midSentence: new Set() }
  let startsSentence = true
  for (const line of prose.split('\n')) {
    // A blank line, a rule ("---") or a table's "|---|" ends a sentence.
    if (!/[\p{L}\p{N}]/u.test(line)) {
      startsSentence = true
      continue
    }
    const heading = HEADING.test(line)
    let rest = line.replace(HEADING, '')
    const marked = LINE_MARKERS.test(rest)
    rest = rest.replace(LINE_MARKERS, '').trimStart()
    const tableRow = rest.startsWith('|')
    const label = tableRow ? null : BOLD_LABEL.exec(rest)
    if (heading || marked || tableRow || label) {
      startsSentence = true
    }
    const segments = tableRow
      ? rest.split('|')
      : label
        ? [label[0], rest.slice(label[0].length)]
        : [rest]
    segments.forEach((segment, n) => {
      if (n > 0) {
        startsSentence = true
      }
      const title = isTitleCase(segment)
      startsSentence = scanSegment(segment, title, startsSentence, found) || title
    })
    if (heading || tableRow) {
      startsSentence = true
    }
  }
  for (const item of found.picked) {
    if (typeof item !== 'string' && item.stands === 'prose') {
      item.words.forEach(word => found.midSentence.add(word))
    }
  }
  return found
}

/** Add what `segment`, a line or a part of one, holds to `found`. Whether
 * the text after it starts a sentence. */
function scanSegment(segment: string, title: boolean, startsSentence: boolean, found: Scan): boolean {
  let run: string[] = []
  let stands: Stands = 'prose'
  const endRun = () => {
    if (run.length > 0) {
      found.picked.push({ words: run, stands })
    }
    run = []
  }
  for (const raw of segment.split(/\s+/)) {
    const word = bare(raw)
    if (!word) {
      continue
    }
    // A dash or other mark between words ends a name, not a sentence.
    if (!/[\p{L}\p{N}]/u.test(word)) {
      endRun()
      continue
    }
    const opensQuote = /^["“‘'(]/.test(raw)
    // A quote is a name of its own, apart from the words before it.
    if (opensQuote) {
      endRun()
    }
    if (isCapitalized(word)) {
      if (run.length === 0) {
        stands = title ? 'title' : opensQuote ? 'quote' : startsSentence ? 'sentence' : 'prose'
      }
      run.push(word)
    } else {
      endRun()
      if (word === word.toLowerCase() && /\p{L}/u.test(word)) {
        found.plain.add(word)
      }
    }
    if (isPath(word)) {
      found.picked.push(lastPart(word))
    } else if (isIdentifier(word) || isAcronym(word)) {
      found.picked.push(word)
    }
    // A name ends where its sentence or clause does.
    if (/[.!?:;,)]$/.test(raw.replace(/["'*_]+$/, '')) || /["”]$/.test(raw)) {
      endRun()
    }
    startsSentence = /[.!?:]["'*_)]*$/.test(raw)
  }
  endRun()
  return startsSentence
}

/** The name `run` is, by the rules above, if it is one. */
function nameOf(run: Run, plain: Set<string>, midSentence: Set<string>): string | undefined {
  if (run.stands === 'title' || (run.stands === 'quote' && run.words.length === 1)) {
    return undefined
  }
  let words = run.words
  if (run.stands === 'sentence' && !midSentence.has(words[0])) {
    words = words.slice(1)
    // One word left tells nothing more than the one before it did: "Show
    // Who" or "Claude Code" at a sentence's start. It is picked where the
    // text says it mid-sentence.
    if (words.length === 1 && !midSentence.has(words[0])) {
      return undefined
    }
  }
  if (words.length === 0 || words.every(word => plain.has(word.toLowerCase()))) {
    return undefined
  }
  return words.join(' ')
}

/** A heading or label in Title Case: two or more words, every one of them
 * capitalized. */
function isTitleCase(segment: string): boolean {
  const words = segment
    .split(/\s+/)
    .map(bare)
    .filter(word => /\p{L}/u.test(word))
  return words.length >= 2 && words.every(word => /^\p{Lu}/u.test(word))
}

/** `raw` without the punctuation and markup around it, or a possessive. */
function bare(raw: string): string {
  return raw
    .replace(/^[^\p{L}\p{N}~./_-]+/u, '')
    .replace(/[^\p{L}\p{N}/_-]+$/u, '')
    .replace(/['’]s$/u, '')
}

/** A file or folder: a path, or a name with an extension. A web address is
 * not said aloud. */
function isPath(word: string): boolean {
  if (word.includes('://')) {
    return false
  }
  if (/^~?\.?\/?[\w.-]+(\/[\w.-]+)+\/?$/.test(word)) {
    return true
  }
  // `register.tsx`, not "e.g" or "3.5".
  return /^[\w-]*[A-Za-z][\w-]*\.[A-Za-z][A-Za-z0-9]{0,4}$/.test(word) && !/^\w\.\w$/.test(word)
}

/** What a path is called: its last part. */
function lastPart(path: string): string {
  const parts = path.split('/').filter(Boolean)
  return parts[parts.length - 1] ?? path
}

/** camelCase, snake_case, or a kebab-case name with a number in it. */
function isIdentifier(word: string): boolean {
  return (
    /[a-z][A-Z]/.test(word) ||
    /^[A-Za-z]\w*_\w+$/.test(word) ||
    (/^[A-Za-z][\w]*(-[\w]+)+$/.test(word) && /\d/.test(word))
  )
}

/** An id a machine made, as a hash, a UUID or a long number: no one says it
 * aloud. Any part of it, between dashes, underscores, dots or slashes, that is
 * six or more hex digits, some of them digits, makes it one. */
function isGenerated(term: string): boolean {
  return term.split(/[-_./]/).some(part => /^[0-9a-f]{6,}$/i.test(part) && /\d/.test(part))
}

function isAcronym(word: string): boolean {
  return /^[A-Z][A-Z0-9]{1,9}$/.test(word) && !NOT_ACRONYMS.has(word)
}

function isCapitalized(word: string): boolean {
  return /^\p{Lu}[\p{Ll}\p{N}]+$/u.test(word) && word !== 'I'
}
