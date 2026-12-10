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
  for (const line of prose.replace(/`[^`\n]+`/g, ' ').split('\n')) {
    pickFromLine(line, add)
  }
  return terms
}

function pickFromLine(line: string, add: (term: string) => void) {
  // A run of capitalized words is one name: "Claude Code".
  let name: string[] = []
  let nameStartsSentence = false
  const endName = () => {
    if (name.length > 1 || (name.length === 1 && !nameStartsSentence)) {
      add(name.join(' '))
    }
    name = []
  }
  let startsSentence = true
  for (const raw of line.split(/\s+/)) {
    const word = bare(raw)
    if (!word) {
      continue
    }
    const opensQuote = /^["“‘'(]/.test(raw)
    // A quote is a name of its own, apart from the words before it.
    if (opensQuote) {
      endName()
    }
    if (isCapitalized(word)) {
      if (name.length === 0) {
        // A quote's first word is capitalized as a sentence's is.
        nameStartsSentence = startsSentence || opensQuote
      }
      name.push(word)
    } else {
      endName()
    }
    if (isPath(word)) {
      add(lastPart(word))
    } else if (isIdentifier(word) || isAcronym(word)) {
      add(word)
    }
    // A name ends where its sentence or clause does.
    if (/[.!?:;,)]$/.test(raw.replace(/["'*_]+$/, '')) || /["”]$/.test(raw)) {
      endName()
    }
    startsSentence = /[.!?:]["'*_)]*$/.test(raw)
  }
  endName()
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
