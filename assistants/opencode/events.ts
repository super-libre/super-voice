// SPDX-License-Identifier: GPL-3.0-only
//
// Hearing the server part's events in the TUI part for as long as it runs.
// OpenCode's TUI hands a plugin events over one stream from its background
// service, and ends it when that service restarts under the TUI, as
// `opencode service restart` does. Its own `events.on` never subscribes
// again, so the TUI part heard nothing more until it was started again,
// though its calls still worked. This subscribes again each time the stream
// ends.

/** How long to wait before subscribing again, at first and at most: the
 * service may still be starting, and each try that fails is one request. */
export const RESUBSCRIBE_MS = 250
export const RESUBSCRIBE_MAX_MS = 1000
/** A stream that lasted this long had connected: the wait after it ends
 * starts short again. */
const CONNECTED_MS = 5000

/** Wait `ms`, or until `signal` aborts. */
function sleep(ms: number, signal: AbortSignal): Promise<void> {
  return new Promise(resolve => {
    const timer = setTimeout(done, ms)
    function done() {
      clearTimeout(timer)
      signal.removeEventListener('abort', done)
      resolve()
    }
    signal.addEventListener('abort', done, { once: true })
  })
}

/** Hand each event `subscribe` gives to `handler`, as OpenCode's
 * `events.on` does, and subscribe again whenever the stream ends or fails.
 * Returns what stops it. */
export function keepListening<Event>(
  subscribe: (signal: AbortSignal) => AsyncIterable<Event>,
  handler: (event: Event) => void,
): () => void {
  const stopped = new AbortController()
  void (async () => {
    let wait = 0
    while (!stopped.signal.aborted) {
      const began = Date.now()
      try {
        for await (const event of subscribe(stopped.signal)) {
          handler(event)
        }
      } catch {
        // The service is down, or the stream broke: subscribed again below.
      }
      if (stopped.signal.aborted) {
        return
      }
      wait =
        Date.now() - began >= CONNECTED_MS
          ? RESUBSCRIBE_MS
          : Math.min(Math.max(wait * 2, RESUBSCRIBE_MS), RESUBSCRIBE_MAX_MS)
      await sleep(wait, stopped.signal)
    }
  })()
  return () => stopped.abort()
}
