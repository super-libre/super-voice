// SPDX-License-Identifier: GPL-3.0-only
//
// When the TUI part sends a session's prompt by itself, as Claude Code's
// plugin sends its prompt box: the prompt holds what the user just dictated
// with Super Voice's shortcut, and they let a dictated prompt send by itself.
// It counts down above the prompt first. A key, a paste, or anything that
// changes the prompt or moves its cursor stops it, and so does leaving the
// prompt, for another session or a dialog. Then it sends the prompt as
// OpenCode's Enter does, all of it, as spoken.
//
// Super Voice is asked whether the prompt holds a dictation as the plugin
// puts one in it, and once the prompt stays still after keys, as when Super
// Voice typed a dictation into it.

/** How long a dictated prompt waits before it is sent, as in Claude Code. */
export const SEND_AFTER_MS = 5_000
/** How often the countdown checks the prompt and redraws. */
export const COUNTDOWN_TICK_MS = 500
/** How long the prompt stays still after a key before Super Voice is asked
 * whether it holds what the user just dictated: Super Voice types the words
 * of a dictation no session took as keys, so they come in a run. */
export const DRAFT_SETTLE_MS = 800

/** The prompt the user types in: its session, its text, and its cursor. */
export type Prompt = { sessionID: string; text: string; cursor: number }

/** What Super Voice said of a prompt not sent yet: whether it holds what
 * the user just dictated, and when the dictation asked Super Voice itself,
 * as "say that again" does, what it did. */
export type Drafted = { dictated?: boolean; answered?: string }

/** What the countdown needs of the TUI part. */
export type Host = {
  /** The prompt of the session shown, while it has the keys: nothing on
   * the home screen, or while a dialog or a menu has them. */
  prompt(): Prompt | undefined
  /** Whether the user lets a prompt dictated into a session send by
   * itself, as Super Voice last said. */
  autosends(): boolean
  /** Whether Talk is doing nothing: it sends what it heard itself. */
  isFree(): boolean
  /** Ask Super Voice whether `prompt` holds what the user just dictated. */
  draft(prompt: Prompt): Promise<Drafted>
  /** Send the prompt as OpenCode's Enter does. */
  submit(): void
  /** Empty the prompt. */
  clear(): void
  /** Show the seconds left before the prompt is sent, or no countdown. */
  show(secondsLeft: number | undefined): void
}

/** Whether `a` and `b` are the same prompt, as the user left it. */
function isSame(a: Prompt, b: Prompt): boolean {
  return a.sessionID === b.sessionID && a.text === b.text && a.cursor === b.cursor
}

/** A dictated prompt's countdown, and the checks that start it. */
export class Autosend {
  private countdown: ReturnType<typeof setInterval> | undefined
  private settle: ReturnType<typeof setTimeout> | undefined
  /** The prompt as the countdown found it: anything else stops it. */
  private filled: Prompt | undefined
  private sendAt = 0
  private isClosed = false

  constructor(private readonly host: Host) {}

  /** Whether a countdown runs. */
  get isCounting(): boolean {
    return this.filled !== undefined
  }

  /** The prompt may hold what the user just dictated: when Super Voice says
   * it does, count down and send it. A dictation that asked Super Voice
   * itself is cleared from it instead, unless the user went on typing. */
  async offer(): Promise<void> {
    const prompt = this.host.prompt()
    if (this.isClosed || this.isCounting || !prompt?.text.trim() || !this.host.isFree()) {
      return
    }
    const drafted = await this.host.draft(prompt).catch((): Drafted => ({}))
    if (drafted.dictated !== true || this.isClosed || this.isCounting) {
      return
    }
    // The user may have gone on typing while Super Voice was asked.
    const now = this.host.prompt()
    if (!now || !isSame(now, prompt) || !this.host.isFree()) {
      return
    }
    if (typeof drafted.answered === 'string') {
      this.host.clear()
      return
    }
    this.start(now)
  }

  /** A key or a paste: the user is at the keys, which stops the countdown.
   * One in the prompt has it checked once it stays still, for a dictation
   * Super Voice typed in, when the user lets one send by itself. */
  pressed(isInPrompt: boolean): void {
    this.stop()
    clearTimeout(this.settle)
    this.settle = undefined
    if (this.isClosed || !isInPrompt) {
      return
    }
    this.settle = setTimeout(() => {
      this.settle = undefined
      if (this.host.autosends()) {
        void this.offer()
      }
    }, DRAFT_SETTLE_MS)
  }

  /** Stop the countdown, if one runs: the words stay for Enter. */
  stop(): void {
    if (!this.isCounting) {
      return
    }
    clearInterval(this.countdown)
    this.countdown = undefined
    this.filled = undefined
    this.host.show(undefined)
  }

  /** Stop everything, for good. */
  close(): void {
    this.isClosed = true
    clearTimeout(this.settle)
    this.settle = undefined
    this.stop()
  }

  private start(prompt: Prompt) {
    this.filled = prompt
    this.sendAt = Date.now() + SEND_AFTER_MS
    this.host.show(Math.ceil(SEND_AFTER_MS / 1000))
    this.countdown = setInterval(() => this.tick(), COUNTDOWN_TICK_MS)
  }

  private tick() {
    const filled = this.filled
    if (!filled) {
      return
    }
    // A click that moves the cursor is no key, so look at the prompt.
    const now = this.host.prompt()
    if (!now || !isSame(now, filled)) {
      this.stop()
      return
    }
    const left = this.sendAt - Date.now()
    if (left > 0) {
      this.host.show(Math.ceil(left / 1000))
      return
    }
    this.stop()
    this.host.submit()
  }
}
