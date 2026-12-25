// SPDX-License-Identifier: GPL-3.0-only
//! Measuring a model's word confidence on this computer.
//!
//! Nothing is measured in advance. The first time a model that reports word
//! confidence is loaded, and its words would be read, the daemon plays it the
//! [reference](super::reference) in the background, clip by clip, through the
//! pass a take's final transcription uses, and asks for its words. Each clip
//! is prepared as a take's audio is, so the model hears the reference as it
//! hears the user, and the scale holds for both. It keeps
//! running sums of the clipped log-odds of each word's number, never the
//! words, and works the model's [scale](Scale) out of them: their mean and
//! their standard deviation. No transcript is involved. It keeps the scale by
//! the model's [`Identity`], and measures again when any part of that changes.
//!
//! The user goes first:
//!
//! - A clip is started only while nobody is dictating, transcribing or
//!   listening to speech. One who starts takes the model as soon as the clip
//!   being heard is done: measuring stops between clips, and resumes from the
//!   clip it reached the next time the daemon has the model to itself.
//! - Measuring is not use. It never loads a model, it stops once the model has
//!   been idle long enough to be unloaded, and the time it holds the model
//!   still counts as idle.
//!
//! An online model is not measured for now: measuring one would send the
//! reference to its provider, and the user would pay for it.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

use log::{debug, info, warn};
use parking_lot::{Mutex, RwLock};
use super_voice_shared::word_confidence::{LogOddsSums, Scale, ScaleState, Words};

use super::WordsWanted;
use super::reference::{Reference, clip_audio};
use super::scales::{FILE, Identity, Scales};
use crate::daemon::types::{SharedLoadedModel, SuperSTTDaemon, normalize_device};
use crate::stt_models::ModelDefinition;
use crate::stt_models::dispatch::{DispatchError, dispatch_transcript};

/// How many times one clip may fail before it is passed over, so a clip a
/// backend always fails does not stop the model from being measured.
const TRIES: u32 = 3;

/// How often a run the user stopped looks whether they are done.
const WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// Why a measuring run stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Ended {
    /// No model is there to measure, or the loaded one is measured.
    NothingToMeasure,
    /// The user is dictating, transcribing or listening to speech.
    UserFirst,
    /// The model has been idle long enough to be unloaded.
    IdleTimeUp,
    /// Another model, or the same one on another framework, took the slot.
    ModelChanged,
    /// The model was unloaded.
    Unloaded,
    /// The backend failed a clip, or the reference could not be decoded.
    Failed,
}

/// What the daemon keeps to measure models' word confidence: the scales it
/// measured, the reference it measures on, and how far it is with each model
/// it has started on.
#[derive(Default)]
pub(crate) struct WordScales {
    pub(super) scales: Scales,
    /// `None` when there is none to measure on: no model is measured then.
    reference: RwLock<Option<Arc<Reference>>>,
    /// How far each model being measured is. In memory only: a daemon that
    /// restarts starts the model over.
    partials: Mutex<HashMap<Identity, Partial>>,
    /// Models whose numbers could not make a scale. Not measured again until
    /// the daemon restarts.
    given_up: Mutex<HashSet<Identity>>,
    /// Whether a measuring run is going, so only one ever is.
    runs: Mutex<Runs>,
    /// Counts the starts and ends of the user's transcriptions: one that came
    /// while a clip was heard used the model.
    uses: AtomicU64,
    /// Transcriptions of the user's audio under way that are not recordings,
    /// which [`RecordingState`](crate::daemon::recording) tells of itself.
    turns: AtomicUsize,
}

/// How far a model is with the reference.
#[derive(Debug, Clone, Default)]
struct Partial {
    /// The next clip it hears.
    next_clip: usize,
    /// Its numbers so far.
    sums: LogOddsSums,
    /// How many times the next clip failed.
    failures: u32,
}

/// Whether a measuring run is going.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Runs {
    #[default]
    Idle,
    Running,
    /// Going, and asked for again since it started: it looks once more
    /// before it ends.
    Again,
}

/// What a run measures: the loaded model, by its identity, the language the
/// reference is in, and the words it asks for.
struct Target {
    identity: Identity,
    language: String,
    wanted: WordsWanted,
}

impl WordScales {
    /// The daemon's: scales kept in `state_dir`, measured on the reference it
    /// ships.
    pub(crate) fn shipped(state_dir: &Path) -> Self {
        let reference = match Reference::shipped() {
            Ok(reference) => Some(Arc::new(reference)),
            Err(e) => {
                warn!(
                    "The word confidence reference cannot be used, so no model is measured: {e:#}"
                );
                None
            }
        };
        Self {
            scales: Scales::on_disk(state_dir.join(FILE)),
            reference: RwLock::new(reference),
            ..Self::default()
        }
    }

    /// Scales kept at `path`, with no reference until one is set.
    #[cfg(test)]
    pub(crate) fn on_disk(path: std::path::PathBuf) -> Self {
        Self {
            scales: Scales::on_disk(path),
            ..Self::default()
        }
    }

    /// Measure on `reference`.
    #[cfg(test)]
    pub(crate) fn set_reference(&self, reference: Reference) {
        *self.reference.write() = Some(Arc::new(reference));
    }

    fn reference(&self) -> Option<Arc<Reference>> {
        self.reference.read().clone()
    }

    /// A transcription the user asked for began or ended.
    pub(crate) fn used(&self) {
        self.uses.fetch_add(1, Ordering::SeqCst);
    }

    /// A transcription of the user's audio, not a recording, is under way
    /// until the turn is dropped. Measuring waits for it.
    pub(crate) fn turn(&self) -> Turn<'_> {
        self.used();
        self.turns.fetch_add(1, Ordering::SeqCst);
        Turn(self)
    }

    fn partial(&self, identity: &Identity) -> Option<Partial> {
        self.partials.lock().get(identity).cloned()
    }

    /// The model `identity` heard its next clip, and sent `words`, if any.
    /// Every word carries the model's number: a list without them was
    /// dropped whole.
    fn heard(&self, identity: &Identity, words: Option<&Words>) {
        let mut partials = self.partials.lock();
        let partial = partials.entry(identity.clone()).or_default();
        for word in words.map_or(&[][..], |w| w.words.as_slice()) {
            partial.sums.add(word.confidence);
        }
        partial.next_clip += 1;
        partial.failures = 0;
    }

    /// The model `identity` failed its next clip: passed over after
    /// [`TRIES`].
    fn failed(&self, identity: &Identity) {
        let mut partials = self.partials.lock();
        let partial = partials.entry(identity.clone()).or_default();
        partial.failures += 1;
        if partial.failures >= TRIES {
            partial.next_clip += 1;
            partial.failures = 0;
        }
    }

    /// Start a run, unless one is going: that one then looks once more
    /// before it ends.
    fn start_run(&self) -> bool {
        let mut runs = self.runs.lock();
        match *runs {
            Runs::Idle => {
                *runs = Runs::Running;
                true
            }
            Runs::Running | Runs::Again => {
                *runs = Runs::Again;
                false
            }
        }
    }

    /// Whether the run that just ended goes once more: it was asked for
    /// since it started.
    fn run_again(&self) -> bool {
        let mut runs = self.runs.lock();
        let again = *runs == Runs::Again;
        *runs = if again { Runs::Running } else { Runs::Idle };
        again
    }
}

/// A transcription of the user's audio under way. See [`WordScales::turn`].
pub(crate) struct Turn<'a>(&'a WordScales);

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.0.turns.fetch_sub(1, Ordering::SeqCst);
        self.0.used();
    }
}

/// Ends a run that panicked, so the next one can start.
struct RunGuard(Arc<WordScales>);

impl Drop for RunGuard {
    fn drop(&mut self) {
        if std::thread::panicking() {
            *self.0.runs.lock() = Runs::Idle;
        }
    }
}

/// When the model was last used, as a clip begins: what its idle time is
/// set back to once the clip is done, since measuring is not use.
struct IdleClock(Option<Instant>);

impl IdleClock {
    fn read(slot: &SharedLoadedModel) -> Self {
        Self(Instant::now().checked_sub(slot.idle_for()))
    }

    /// Give back the idle time the clip took. The idle check counts a model
    /// it finds held as used now, and a clip holds it.
    fn give_back(self, slot: &SharedLoadedModel) {
        let Some(last) = self.0 else {
            return;
        };
        let Some(now) = Instant::now().checked_sub(slot.idle_for()) else {
            return;
        };
        if let Some(by) = now.checked_duration_since(last)
            && !by.is_zero()
        {
            // The slot's only way to set its clock back; an engine change for
            // this alone is not worth it.
            slot.backdate(by);
        }
    }
}

/// The tag of English the model takes, by its manifest: the language of the
/// reference. `None` for a model that takes no English, which is not
/// measured: its numbers on English speech would not be its usual ones.
///
/// Read as a post-processor's languages are: a multilingual model that lists
/// none takes any, and a tag is compared on its primary subtag.
fn english(def: &ModelDefinition) -> Option<String> {
    let is_english = |tag: &str| {
        tag.split(['-', '_'])
            .next()
            .is_some_and(|primary| primary.eq_ignore_ascii_case("en"))
    };
    if !def.is_multilingual {
        return is_english(&def.primary_language).then(|| def.primary_language.clone());
    }
    if def.supported_languages.is_empty() {
        return Some("en".to_string());
    }
    def.supported_languages
        .iter()
        .find(|tag| is_english(tag))
        .cloned()
}

impl SuperSTTDaemon {
    /// Measure the loaded model in the background, if it is one to measure.
    /// Called whenever that may have become so: a model loaded, the user's
    /// use of one ended, a model's word confidence turned on.
    pub(crate) fn measure_word_confidence_soon(&self) {
        if self.word_scales.reference().is_none() || !self.word_scales.start_run() {
            return;
        }
        let daemon = self.clone();
        tokio::spawn(async move {
            let _guard = RunGuard(Arc::clone(&daemon.word_scales));
            loop {
                let ended = daemon.measure_word_confidence().await;
                if ended == Ended::UserFirst {
                    // Speech that ends starts no run, so this one waits for
                    // the user rather than end.
                    tokio::time::sleep(WAIT).await;
                    continue;
                }
                debug!("Measuring word confidence stopped: {ended:?}");
                if !daemon.word_scales.run_again() {
                    break;
                }
            }
        });
    }

    /// Measure the loaded model until it is measured, or until measuring must
    /// stop: the user goes first, the model may sleep, or it is gone.
    pub(crate) async fn measure_word_confidence(&self) -> Ended {
        let Some(reference) = self.word_scales.reference() else {
            return Ended::NothingToMeasure;
        };
        let mut samples: Option<Arc<[i16]>> = None;
        loop {
            if self.user_goes_first() {
                return Ended::UserFirst;
            }
            let Some(target) = self.measuring_target(&reference).await else {
                return Ended::NothingToMeasure;
            };
            if self.idle_time_is_up().await {
                return Ended::IdleTimeUp;
            }
            let partial = self
                .word_scales
                .partial(&target.identity)
                .unwrap_or_else(|| {
                    self.start_measuring(&target, reference.clips.len());
                    Partial::default()
                });
            let Some(clip) = reference.clips.get(partial.next_clip).cloned() else {
                self.finish(&target, &partial, reference.clips.len()).await;
                continue;
            };
            let all = match &samples {
                Some(all) => Arc::clone(all),
                None => match decode(&reference).await {
                    Ok(all) => Arc::clone(samples.insert(all)),
                    Err(e) => {
                        warn!("The word confidence reference does not decode: {e:#}");
                        return Ended::Failed;
                    }
                },
            };
            // Prepared exactly as a take's final pass prepares its audio: a
            // shift the preparation makes in the model's numbers is then in
            // both its scale and its words, and cancels out.
            let prepared = match self
                .audio_processor
                .process_audio(&clip_audio(&all, clip), 16_000)
            {
                Ok(prepared) => prepared,
                Err(e) => {
                    warn!("A clip of the word confidence reference could not be prepared: {e:#}");
                    return Ended::Failed;
                }
            };
            if let Some(ended) = self.hear(&target, prepared).await {
                return ended;
            }
        }
    }

    /// Play the model one clip, and keep what it gave. `None` when measuring
    /// goes on; otherwise why it stops.
    async fn hear(&self, target: &Target, clip: Vec<f32>) -> Option<Ended> {
        let idle = IdleClock::read(&self.model);
        let uses = self.word_scales.uses.load(Ordering::SeqCst);
        let heard = dispatch_transcript(
            &self.model,
            clip,
            16_000,
            Some(target.language.clone()),
            None,
            Some(target.wanted.clone()),
        )
        .await;
        if !self.user_goes_first() && self.word_scales.uses.load(Ordering::SeqCst) == uses {
            idle.give_back(&self.model);
        }
        // The clip counts only if the model measured heard it: a switch may
        // have replaced it while the clip waited for the slot.
        match self.loaded_transcription().await {
            None => return Some(Ended::Unloaded),
            Some((def, framework)) => {
                let now = self.identity_of(&def, &framework).await;
                if now.as_ref() != Some(&target.identity) {
                    return Some(Ended::ModelChanged);
                }
            }
        }
        let id = &target.identity;
        match heard {
            Ok(transcript) => {
                self.word_scales.heard(id, transcript.words.as_ref());
                None
            }
            Err(DispatchError::NotLoaded) => Some(Ended::Unloaded),
            Err(DispatchError::Failed(e)) => {
                warn!(
                    "{} failed a clip of the word confidence reference: {e:#}",
                    id.model
                );
                self.word_scales.failed(id);
                Some(Ended::Failed)
            }
            Err(DispatchError::Join(e)) => {
                warn!(
                    "{} failed a clip of the word confidence reference: {e}",
                    id.model
                );
                self.word_scales.failed(id);
                Some(Ended::Failed)
            }
        }
    }

    /// Start measuring `target` from its first clip.
    fn start_measuring(&self, target: &Target, clips: usize) {
        let id = &target.identity;
        info!(
            "Measuring {}'s word confidence on {} over {clips} clips of public speech",
            id.model, id.framework
        );
        self.word_scales
            .partials
            .lock()
            .insert(id.clone(), Partial::default());
        self.publish_settings_changed("word_confidence");
    }

    /// `target` heard every clip: keep its scale, or give it up when its
    /// numbers cannot make one.
    async fn finish(&self, target: &Target, partial: &Partial, clips: usize) {
        let id = &target.identity;
        self.word_scales.partials.lock().remove(id);
        let count = partial.sums.count;
        // Fewer numbers than clips: the model gave its words for few of them.
        let scale = partial
            .sums
            .scale()
            .filter(|_| count >= u64::try_from(clips).unwrap_or(u64::MAX));
        if let Some(scale) = scale {
            info!(
                "Measured {}'s word confidence on {} over {count} words: centre {:.3}, spread {:.3}",
                id.model, id.framework, scale.centre, scale.spread
            );
            self.word_scales.scales.put(id.clone(), scale, count).await;
        } else {
            warn!(
                "{} gave {count} numbers for its words over {clips} clips of public speech, \
                 too few to scale its word confidence: it gives the post-processor no words",
                id.model
            );
            self.word_scales.given_up.lock().insert(id.clone());
        }
        self.publish_settings_changed("word_confidence");
    }

    /// The model to measure, if any: a model is loaded that reports word
    /// confidence, runs on this computer and takes English; its words would
    /// be read; the user has not turned them off; and the daemon has no scale
    /// for its identity.
    async fn measuring_target(&self, reference: &Reference) -> Option<Target> {
        if !self.words_are_read().await {
            return None;
        }
        let (def, framework) = self.loaded_transcription().await?;
        // An online model is not measured for now: that would send the
        // reference to its provider, at the user's cost.
        if !def.product.reports_word_confidence || def.is_online() {
            return None;
        }
        if !self
            .config
            .read()
            .await
            .model_word_confidence_enabled(&def.source, &def.name)
        {
            return None;
        }
        let language = english(&def)?;
        let identity = self.identity_on(&def, &framework, &reference.id).await?;
        if self.word_scales.scales.get(&identity).is_some()
            || self.word_scales.given_up.lock().contains(&identity)
        {
            return None;
        }
        Some(Target {
            wanted: WordsWanted {
                source: def.source,
                model: def.name,
                framework,
                scale: Scale::LOG_ODDS,
            },
            identity,
            language,
        })
    }

    /// Whether the user is using what measuring would: dictating, having
    /// audio transcribed, or listening to speech.
    fn user_goes_first(&self) -> bool {
        self.recording.is_busy()
            || self.word_scales.turns.load(Ordering::SeqCst) > 0
            || self.tts.is_busy()
    }

    /// Whether the model has gone unused long enough to be unloaded: the idle
    /// unload is left to it.
    async fn idle_time_is_up(&self) -> bool {
        let after = self.config.read().await.idle_unload.after();
        after.is_some_and(|after| self.model.idle_for() >= after)
    }

    /// The loaded transcription model, and the framework it runs on.
    pub(super) async fn loaded_transcription(&self) -> Option<(ModelDefinition, String)> {
        let guard = self.model.read().await;
        let loaded = guard.as_ref()?;
        Some((
            loaded.definition.clone(),
            normalize_device(&loaded.instance.device()),
        ))
    }

    /// `def`'s identity on `framework`, measured on the daemon's reference.
    /// `None` with no reference, or when its backend is not installed.
    pub(super) async fn identity_of(
        &self,
        def: &ModelDefinition,
        framework: &str,
    ) -> Option<Identity> {
        let reference = self.word_scales.reference()?;
        self.identity_on(def, framework, &reference.id).await
    }

    async fn identity_on(
        &self,
        def: &ModelDefinition,
        framework: &str,
        reference: &str,
    ) -> Option<Identity> {
        Some(Identity {
            source: def.source.clone(),
            version: self.backend_version(&def.source).await?,
            model: def.name.clone(),
            framework: framework.to_string(),
            reference: reference.to_string(),
        })
    }

    /// The version of the installed backend whose source is `source`.
    async fn backend_version(&self, source: &str) -> Option<String> {
        self.backends
            .read()
            .await
            .iter()
            .find(|b| b.source == source)
            .map(|b| b.version.clone())
    }

    /// How far the daemon is with `def`'s scale, and while it measures, how
    /// many clips the model has heard of how many. For a model that is not
    /// loaded, whose framework the daemon does not know, it answers for any.
    pub(super) async fn scale_state(
        &self,
        def: &ModelDefinition,
    ) -> (ScaleState, Option<(usize, usize)>) {
        let Some(reference) = self.word_scales.reference() else {
            return (ScaleState::NotMeasured, None);
        };
        let Some(version) = self.backend_version(&def.source).await else {
            return (ScaleState::NotMeasured, None);
        };
        let total = reference.clips.len();
        let loaded = self
            .loaded_transcription()
            .await
            .filter(|(l, _)| l.source == def.source && l.name == def.name);
        let scales = &self.word_scales;
        let partial = if let Some((_, framework)) = loaded {
            let identity = Identity {
                source: def.source.clone(),
                version,
                model: def.name.clone(),
                framework,
                reference: reference.id.clone(),
            };
            if scales.scales.get(&identity).is_some() {
                return (ScaleState::Measured, None);
            }
            scales.partial(&identity)
        } else {
            if scales.scales.measured_on_any_framework(
                &def.source,
                &version,
                &def.name,
                &reference.id,
            ) {
                return (ScaleState::Measured, None);
            }
            scales
                .partials
                .lock()
                .iter()
                .find(|(id, _)| {
                    id.source == def.source
                        && id.version == version
                        && id.model == def.name
                        && id.reference == reference.id
                })
                .map(|(_, partial)| partial.clone())
        };
        match partial {
            Some(partial) => (ScaleState::Measuring, Some((partial.next_clip, total))),
            None => (ScaleState::NotMeasured, None),
        }
    }
}

/// `reference`'s samples, decoded on a blocking thread.
async fn decode(reference: &Arc<Reference>) -> anyhow::Result<Arc<[i16]>> {
    let reference = Arc::clone(reference);
    tokio::task::spawn_blocking(move || reference.samples()).await?
}

/// Make `daemon` hold `scale` for the transcription model in its slot, as if
/// it had measured it: on the test reference, with the model's backend
/// installed.
#[cfg(test)]
pub(crate) async fn measured(daemon: &SuperSTTDaemon, scale: Scale) {
    if daemon.word_scales.reference().is_none() {
        daemon
            .word_scales
            .set_reference(super::fixtures::reference());
    }
    let (def, framework) = daemon
        .loaded_transcription()
        .await
        .expect("a model is loaded");
    if daemon.backend_version(&def.source).await.is_none() {
        let backend = super::fixtures::backend(&def.source, "1.0.0", vec![def.clone()]);
        daemon.backends.write().await.push(backend);
    }
    let identity = daemon
        .identity_of(&def, &framework)
        .await
        .expect("an identity");
    daemon.word_scales.scales.put(identity, scale, 1000).await;
}

#[cfg(test)]
mod tests;
