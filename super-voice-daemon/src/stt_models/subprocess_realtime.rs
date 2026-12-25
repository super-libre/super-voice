// SPDX-License-Identifier: GPL-3.0-only
//! The daemon's side of a realtime session with a subprocess backend.
//!
//! A subprocess backend serves `GET /v1/transcribe/realtime` and speaks the
//! same consumer frames a WASM backend's session does: a `start` text frame,
//! PCM16 LE audio in binary frames, `stop`, and back `preview`, `done` or
//! `error`. [`relay`] carries those frames between the daemon's recording loop
//! and the backend's socket until the session ends.
//!
//! The recording loop is the only client. It sends `"sample_rate":16000` and
//! whole PCM16 samples in every binary frame, so the relay passes its frames
//! to the backend as they are.

use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use futures::{Sink, SinkExt, Stream, StreamExt};
use serde_json::Value;
use super_engine_daemon::realtime::{CloseFrame, ConsumerStreamTransport, WsFrame};
use tokio::sync::watch;

/// How long the relay waits for the backend's next frame once the client sent
/// `stop` or hung up. Idle, not total: each backend frame starts it again, so a
/// slow device still draining its backlog with previews is not cut off.
pub(crate) const STOP_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// How long the relay waits for its close of the backend socket to go out. A
/// stalled backend that stopped reading may never take it; dropping the
/// socket then closes it anyway.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);

/// The `type` of a consumer JSON frame, if it is one.
fn frame_type(text: &str) -> Option<String> {
    let value: Value = serde_json::from_str(text).ok()?;
    value.get("type")?.as_str().map(str::to_owned)
}

/// Carry one realtime session between a client (`transport`) and a backend's
/// socket (`to_backend`, `from_backend`) until it ends.
///
/// The two directions run at once, so a backend writing previews never waits
/// on the relay writing audio. Frames go each way as they are.
///
/// Before `stop` there is no idle timeout. Once the client sends `stop` or a
/// Close, or hangs up (the backend is then sent a Close), the relay gives up
/// when the backend sends nothing for `stop_idle_timeout`. At any time, it also
/// gives up when one frame waits `stop_idle_timeout` for the backend to read
/// it: a backend that stopped reading would otherwise hold the client, and the
/// model, forever.
///
/// Returns `Ok` once a `done` is forwarded, without waiting for the backend to
/// close. Every other end is an error: an `error` frame (naming its message),
/// the backend closing or failing, or either timeout. On every end the backend
/// socket is closed.
///
/// # Errors
///
/// Any end other than a forwarded `done`, as above.
pub(crate) async fn relay<Tx, Rx>(
    mut to_backend: Tx,
    from_backend: Rx,
    transport: ConsumerStreamTransport,
    stop_idle_timeout: Duration,
) -> Result<()>
where
    Tx: Sink<WsFrame, Error = anyhow::Error> + Unpin + Send,
    Rx: Stream<Item = Result<WsFrame>> + Unpin + Send,
{
    let ConsumerStreamTransport { incoming, outgoing } = transport;
    // Set once the client sent `stop` or hung up: the idle timer runs from then.
    let (stopped_tx, stopped_rx) = watch::channel(false);

    let result = {
        let upstream = client_to_backend(incoming, &mut to_backend, &stopped_tx, stop_idle_timeout);
        let downstream = backend_to_client(from_backend, &outgoing, stopped_rx, stop_idle_timeout);
        tokio::pin!(upstream, downstream);
        let mut upstream_done = false;
        loop {
            tokio::select! {
                biased;
                result = &mut downstream => break result,
                result = &mut upstream, if !upstream_done => match result {
                    Ok(()) => upstream_done = true,
                    Err(e) => break Err(e),
                },
            }
        }
    };

    // Sends a Close the session has not sent yet, and flushes one it has: a
    // queued reply to the backend's own close goes out only on a close or a
    // flush.
    match tokio::time::timeout(CLOSE_TIMEOUT, to_backend.close()).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => log::debug!("realtime relay could not close the backend socket: {e:#}"),
        Err(_) => log::debug!("realtime relay gave up closing a backend that stopped reading"),
    }
    result
}

/// The client's half of [`relay`]: send each client frame to the backend.
/// Ends `Ok` once the client hangs up (after sending the backend a Close) or
/// the backend's socket is gone, and `Err` on a frame the backend leaves
/// unread for `stall_timeout`.
async fn client_to_backend<Tx>(
    mut incoming: tokio::sync::mpsc::Receiver<WsFrame>,
    to_backend: &mut Tx,
    stopped: &watch::Sender<bool>,
    stall_timeout: Duration,
) -> Result<()>
where
    Tx: Sink<WsFrame, Error = anyhow::Error> + Unpin + Send,
{
    while let Some(frame) = incoming.recv().await {
        // Armed as `stop` (or a Close) arrives rather than once it is sent.
        // That only helps when the backend stops reading at that very frame;
        // one that stopped earlier leaves an audio frame unsent, which the
        // stall timeout below ends.
        let ends_the_take = match &frame {
            WsFrame::Text(text) => frame_type(text).as_deref() == Some("stop"),
            WsFrame::Close(_) => true,
            WsFrame::Binary(_) => false,
        };
        if ends_the_take {
            stopped.send_replace(true);
        }
        match tokio::time::timeout(stall_timeout, to_backend.send(frame)).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                // The backend's socket is gone. Its stream says how the
                // session ended, or the idle timer ends it.
                log::debug!("realtime relay could not write to the backend: {e:#}");
                stopped.send_replace(true);
                return Ok(());
            }
            Err(_) => return Err(stopped_reading(stall_timeout)),
        }
    }
    // The client hung up without waiting for the transcript.
    stopped.send_replace(true);
    let close = WsFrame::Close(CloseFrame {
        code: 1000,
        reason: String::new(),
    });
    match tokio::time::timeout(stall_timeout, to_backend.send(close)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(e)) => {
            log::debug!("realtime relay could not close the backend session: {e:#}");
            Ok(())
        }
        Err(_) => Err(stopped_reading(stall_timeout)),
    }
}

/// The error for a backend that left one frame unread for `stall_timeout`.
fn stopped_reading(stall_timeout: Duration) -> anyhow::Error {
    anyhow!(
        "the backend stopped reading: one frame waited {} s",
        stall_timeout.as_secs()
    )
}

/// The backend's half of [`relay`]: forward every backend frame to the client
/// until a `done` (`Ok`) or any other end (`Err`). Once `stopped` is set, gives
/// up when the backend sends nothing for `stop_idle_timeout`.
async fn backend_to_client<Rx>(
    mut from_backend: Rx,
    outgoing: &tokio::sync::mpsc::UnboundedSender<WsFrame>,
    mut stopped: watch::Receiver<bool>,
    stop_idle_timeout: Duration,
) -> Result<()>
where
    Rx: Stream<Item = Result<WsFrame>> + Unpin + Send,
{
    loop {
        let next = if *stopped.borrow_and_update() {
            tokio::time::timeout(stop_idle_timeout, from_backend.next())
                .await
                .map_err(|_| {
                    anyhow!(
                        "the backend sent nothing for {} s after the session stopped",
                        stop_idle_timeout.as_secs()
                    )
                })?
        } else {
            tokio::select! {
                next = from_backend.next() => next,
                // The relay holds the sender until this returns, so this only
                // wakes on a change.
                _ = stopped.changed() => continue,
            }
        };
        let frame = match next {
            None => anyhow::bail!("the backend ended the session without a transcript"),
            Some(frame) => frame.context("the backend's realtime session failed")?,
        };
        let _ = outgoing.send(frame.clone());
        match frame {
            WsFrame::Close(_) => {
                anyhow::bail!("the backend closed the session without a transcript")
            }
            WsFrame::Text(text) => {
                let Ok(value) = crate::stt_models::v1::read_json(text.as_bytes()) else {
                    continue;
                };
                match value.get("type").and_then(Value::as_str) {
                    Some("done") => return Ok(()),
                    Some("error") => {
                        let message = value
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("unknown error");
                        anyhow::bail!("the backend ended the session: {message}");
                    }
                    _ => {}
                }
            }
            WsFrame::Binary(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::pin::Pin;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::task::{Context, Poll};

    use futures::channel::mpsc as fmpsc;
    use futures::{Sink, SinkExt, StreamExt};
    use serde_json::{Value, json};
    use super_engine_daemon::realtime::{
        CONSUMER_INCOMING_CAPACITY, CloseFrame, ConsumerStreamTransport, WsFrame,
    };
    use tokio::sync::mpsc;

    /// The backend's half of the socket, as the relay sees it: a sink that
    /// records whether the relay closed it, so a test can tell a close from a
    /// drop.
    struct BackendSink {
        inner: futures::sink::SinkMapErr<
            fmpsc::UnboundedSender<WsFrame>,
            fn(fmpsc::SendError) -> anyhow::Error,
        >,
        closed: Arc<AtomicBool>,
    }

    impl Sink<WsFrame> for BackendSink {
        type Error = anyhow::Error;

        fn poll_ready(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<anyhow::Result<()>> {
            Pin::new(&mut self.inner).poll_ready(cx)
        }

        fn start_send(mut self: Pin<&mut Self>, item: WsFrame) -> anyhow::Result<()> {
            Pin::new(&mut self.inner).start_send(item)
        }

        fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<anyhow::Result<()>> {
            Pin::new(&mut self.inner).poll_flush(cx)
        }

        fn poll_close(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<anyhow::Result<()>> {
            self.closed.store(true, Ordering::SeqCst);
            Pin::new(&mut self.inner).poll_close(cx)
        }
    }

    /// Everything a test drives: the client's ends, the backend's ends, and the
    /// relay's arguments.
    struct Harness {
        /// The client sends frames here.
        client_tx: mpsc::Sender<WsFrame>,
        /// The client reads what the relay forwards here.
        client_rx: mpsc::UnboundedReceiver<WsFrame>,
        /// What the relay sent the backend.
        backend_rx: fmpsc::UnboundedReceiver<WsFrame>,
        /// The backend sends frames (or a stream error) here.
        backend_tx: fmpsc::UnboundedSender<anyhow::Result<WsFrame>>,
        /// Set once the relay closes its sink to the backend.
        backend_closed: Arc<AtomicBool>,
        to_backend: Option<BackendSink>,
        from_backend: Option<fmpsc::UnboundedReceiver<anyhow::Result<WsFrame>>>,
        transport: Option<ConsumerStreamTransport>,
    }

    fn harness() -> Harness {
        let (client_tx, incoming) = mpsc::channel(CONSUMER_INCOMING_CAPACITY);
        let (outgoing, client_rx) = mpsc::unbounded_channel();
        let (sink_tx, backend_rx) = fmpsc::unbounded();
        let (backend_tx, from_backend) = fmpsc::unbounded();
        let backend_closed = Arc::new(AtomicBool::new(false));
        let to_backend = BackendSink {
            inner: sink_tx.sink_map_err(anyhow::Error::from as fn(_) -> _),
            closed: Arc::clone(&backend_closed),
        };
        Harness {
            client_tx,
            client_rx,
            backend_rx,
            backend_tx,
            backend_closed,
            to_backend: Some(to_backend),
            from_backend: Some(from_backend),
            transport: Some(ConsumerStreamTransport { incoming, outgoing }),
        }
    }

    impl Harness {
        /// Start the relay on its own task.
        fn spawn(&mut self) -> tokio::task::JoinHandle<anyhow::Result<()>> {
            let to_backend = self.to_backend.take().unwrap();
            let from_backend = self.from_backend.take().unwrap();
            let transport = self.transport.take().unwrap();
            tokio::spawn(relay(
                to_backend,
                from_backend,
                transport,
                STOP_IDLE_TIMEOUT,
            ))
        }

        async fn client_sends(&self, frame: WsFrame) {
            self.client_tx.send(frame).await.unwrap();
        }

        fn backend_sends(&self, frame: WsFrame) {
            self.backend_tx.unbounded_send(Ok(frame)).unwrap();
        }

        async fn backend_receives(&mut self) -> WsFrame {
            self.backend_rx
                .next()
                .await
                .expect("the relay sent the backend nothing")
        }

        /// Everything the client has been sent so far.
        fn client_received(&mut self) -> Vec<WsFrame> {
            let mut frames = Vec::new();
            while let Ok(frame) = self.client_rx.try_recv() {
                frames.push(frame);
            }
            frames
        }
    }

    fn text(value: Value) -> WsFrame {
        WsFrame::Text(value.to_string())
    }

    fn start(rate: u32) -> WsFrame {
        text(json!({"type": "start", "sample_rate": rate}))
    }

    fn stop() -> WsFrame {
        text(json!({"type": "stop"}))
    }

    fn preview(words: &str) -> WsFrame {
        text(json!({"type": "preview", "text": words}))
    }

    fn done(transcription: &str) -> WsFrame {
        text(json!({"type": "done", "transcription": transcription}))
    }

    fn json_of(frame: &WsFrame) -> Value {
        match frame {
            WsFrame::Text(t) => serde_json::from_str(t).unwrap(),
            other => panic!("expected a text frame, got {other:?}"),
        }
    }

    /// `samples` of PCM16 LE audio: a ramp, so it is not silence.
    fn pcm16(samples: usize) -> Vec<u8> {
        (0..samples)
            .flat_map(|i| {
                #[allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)]
                let value = ((i % 2000) as i16 - 1000) * 10;
                value.to_le_bytes()
            })
            .collect()
    }

    #[tokio::test]
    async fn a_session_relays_frames_and_ends_on_done() {
        let mut h = harness();
        let session = h.spawn();

        h.client_sends(start(16000)).await;
        h.client_sends(WsFrame::Binary(vec![1, 2, 3, 4])).await;
        h.client_sends(stop()).await;
        // Every frame reaches the backend as the recording loop sent it.
        assert_eq!(h.backend_receives().await, start(16000));
        assert_eq!(
            h.backend_receives().await,
            WsFrame::Binary(vec![1, 2, 3, 4])
        );
        assert_eq!(h.backend_receives().await, stop());

        h.backend_sends(preview("a"));
        h.backend_sends(done("ab"));
        session.await.unwrap().unwrap();

        assert_eq!(h.client_received(), vec![preview("a"), done("ab")]);
        // Nothing more reached the backend, and the relay closed its socket.
        assert_eq!(h.backend_rx.next().await, None);
        assert!(h.backend_closed.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn done_ends_the_session_without_waiting_for_close() {
        let mut h = harness();
        let session = h.spawn();
        h.client_sends(start(16000)).await;
        h.client_sends(stop()).await;
        h.backend_sends(done("hello"));

        // The test closes nothing: the backend keeps its socket open, and the
        // client keeps its sender.
        let result = tokio::time::timeout(std::time::Duration::from_secs(5), session)
            .await
            .expect("the relay waited for a close after done");
        result.unwrap().unwrap();
        assert!(h.backend_closed.load(Ordering::SeqCst));
    }

    /// A word's confidence Python wrote as a bare `NaN` is not JSON, and the `done`
    /// it is in still ends the session with its transcript.
    #[tokio::test(start_paused = true)]
    async fn a_done_with_a_nan_confidence_ends_the_session() {
        let mut h = harness();
        let session = h.spawn();
        h.client_sends(start(16000)).await;
        h.client_sends(stop()).await;
        h.backend_sends(WsFrame::Text(
            r#"{"type":"done","transcription":"hi",
                "words":[{"text":"hi","confidence":NaN}]}"#
                .to_string(),
        ));
        session.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn an_error_frame_ends_the_session_with_its_message() {
        let mut h = harness();
        let session = h.spawn();
        h.client_sends(start(16000)).await;
        let busy = text(json!({"type": "error", "message": "busy"}));
        h.backend_sends(busy.clone());

        let err = session.await.unwrap().unwrap_err();
        assert!(format!("{err:#}").contains("busy"), "{err:#}");
        assert_eq!(h.client_received(), vec![busy]);
        assert!(h.backend_closed.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn a_backend_that_closes_without_done_is_an_error() {
        let mut h = harness();
        let session = h.spawn();
        h.client_sends(start(16000)).await;
        h.client_sends(stop()).await;
        let close = WsFrame::Close(CloseFrame {
            code: 1000,
            reason: String::new(),
        });
        h.backend_sends(preview("a"));
        h.backend_sends(close.clone());

        assert!(session.await.unwrap().is_err());
        assert_eq!(h.client_received(), vec![preview("a"), close]);
        assert!(h.backend_closed.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn a_backend_stream_error_ends_the_session() {
        let mut h = harness();
        let session = h.spawn();
        h.client_sends(start(16000)).await;
        // Before stop, when no idle timer runs: the error alone ends it.
        h.backend_tx
            .unbounded_send(Err(anyhow::anyhow!("connection reset")))
            .unwrap();

        let err = session.await.unwrap().unwrap_err();
        assert!(format!("{err:#}").contains("connection reset"), "{err:#}");
        assert!(h.backend_closed.load(Ordering::SeqCst));
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_backend_after_stop_times_out() {
        let mut h = harness();
        let session = h.spawn();
        let began = tokio::time::Instant::now();
        h.client_sends(start(16000)).await;
        h.client_sends(stop()).await;

        // The backend says nothing, and keeps its socket open.
        let err = session.await.unwrap().unwrap_err();
        assert!(
            began.elapsed() >= STOP_IDLE_TIMEOUT,
            "{:?}",
            began.elapsed()
        );
        assert!(format!("{err:#}").contains("30 s"), "{err:#}");
        assert!(h.backend_closed.load(Ordering::SeqCst));
        drop(h.backend_tx);
    }

    #[tokio::test(start_paused = true)]
    async fn a_backend_still_sending_after_stop_is_waited_for() {
        let mut h = harness();
        let session = h.spawn();
        let began = tokio::time::Instant::now();
        h.client_sends(start(16000)).await;
        h.client_sends(stop()).await;

        // A slow device draining its backlog: a preview every 20 s, then done
        // at 70 s, well past one idle timeout in total.
        let backend_tx = h.backend_tx.clone();
        tokio::spawn(async move {
            for n in 1..=3 {
                tokio::time::sleep(std::time::Duration::from_secs(20)).await;
                backend_tx
                    .unbounded_send(Ok(preview(&n.to_string())))
                    .unwrap();
            }
            tokio::time::sleep(std::time::Duration::from_secs(10)).await;
            backend_tx.unbounded_send(Ok(done("slow"))).unwrap();
        });

        session.await.unwrap().unwrap();
        assert_eq!(began.elapsed(), std::time::Duration::from_secs(70));
        assert_eq!(h.client_received().last(), Some(&done("slow")));
    }

    #[tokio::test(start_paused = true)]
    async fn a_client_that_hangs_up_closes_the_backend() {
        let mut h = harness();
        let session = h.spawn();
        h.client_sends(start(16000)).await;
        assert_eq!(json_of(&h.backend_receives().await)["type"], "start");

        // The client goes away without stop.
        let (replacement, _) = mpsc::channel(1);
        drop(std::mem::replace(&mut h.client_tx, replacement));
        assert!(matches!(h.backend_receives().await, WsFrame::Close(_)));

        // The backend answers by ending its stream.
        let (replacement, _) = fmpsc::unbounded();
        drop(std::mem::replace(&mut h.backend_tx, replacement));
        let err = session.await.unwrap().unwrap_err();
        assert!(
            format!("{err:#}").contains("without a transcript"),
            "{err:#}"
        );
        assert!(h.backend_closed.load(Ordering::SeqCst));
    }

    #[tokio::test(start_paused = true)]
    async fn a_client_that_hangs_up_gives_up_on_a_silent_backend() {
        let mut h = harness();
        let session = h.spawn();
        h.client_sends(start(16000)).await;
        let (replacement, _) = mpsc::channel(1);
        drop(std::mem::replace(&mut h.client_tx, replacement));

        // The backend neither answers nor ends its stream.
        let began = tokio::time::Instant::now();
        assert!(session.await.unwrap().is_err());
        assert!(began.elapsed() >= STOP_IDLE_TIMEOUT);
        assert!(h.backend_closed.load(Ordering::SeqCst));
    }

    /// A backend that is alive but never reads: every send and the close stay
    /// pending forever.
    struct StuckSink {
        closed: Arc<AtomicBool>,
    }

    impl Sink<WsFrame> for StuckSink {
        type Error = anyhow::Error;

        fn poll_ready(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<anyhow::Result<()>> {
            Poll::Pending
        }

        fn start_send(self: Pin<&mut Self>, _: WsFrame) -> anyhow::Result<()> {
            unreachable!("poll_ready never says ready")
        }

        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<anyhow::Result<()>> {
            Poll::Pending
        }

        fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<anyhow::Result<()>> {
            self.closed.store(true, Ordering::SeqCst);
            Poll::Pending
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_backend_that_stops_reading_before_stop_is_given_up() {
        let (client_tx, incoming) = mpsc::channel(CONSUMER_INCOMING_CAPACITY);
        let (outgoing, _client_rx) = mpsc::unbounded_channel();
        // The backend's stream stays open and silent.
        let (_backend_tx, from_backend) = fmpsc::unbounded::<anyhow::Result<WsFrame>>();
        let closed = Arc::new(AtomicBool::new(false));
        let to_backend = StuckSink {
            closed: Arc::clone(&closed),
        };
        let session = tokio::spawn(relay(
            to_backend,
            from_backend,
            ConsumerStreamTransport { incoming, outgoing },
            STOP_IDLE_TIMEOUT,
        ));

        // The client keeps streaming and never sends stop.
        let began = tokio::time::Instant::now();
        client_tx.send(start(16000)).await.unwrap();
        client_tx.send(WsFrame::Binary(pcm16(160))).await.unwrap();

        let err = session.await.unwrap().unwrap_err();
        assert!(
            began.elapsed() >= STOP_IDLE_TIMEOUT,
            "{:?}",
            began.elapsed()
        );
        assert!(
            began.elapsed() <= STOP_IDLE_TIMEOUT + CLOSE_TIMEOUT,
            "{:?}",
            began.elapsed()
        );
        assert!(format!("{err:#}").contains("stopped reading"), "{err:#}");
        assert!(closed.load(Ordering::SeqCst));
        drop(client_tx);
    }

    #[tokio::test(start_paused = true)]
    async fn a_client_close_frame_starts_the_idle_timer() {
        let mut h = harness();
        let session = h.spawn();
        h.client_sends(start(16000)).await;
        h.client_sends(WsFrame::Close(CloseFrame {
            code: 1000,
            reason: String::new(),
        }))
        .await;

        // The client keeps its sender and the backend stays silent.
        let began = tokio::time::Instant::now();
        assert!(session.await.unwrap().is_err());
        assert!(began.elapsed() >= STOP_IDLE_TIMEOUT);
        assert!(matches!(h.backend_rx.next().await, Some(WsFrame::Text(_))));
        assert!(matches!(h.backend_rx.next().await, Some(WsFrame::Close(_))));
    }
}
