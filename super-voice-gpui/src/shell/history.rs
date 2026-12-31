// SPDX-License-Identifier: GPL-3.0-only
//! The places the window showed, which Back and Forward move through.
//!
//! The window records each place it shows ([`History::visit`]). Back steps to
//! the place before, and Forward to the place Back left; a new place drops
//! the places forward. A place that is gone by then is passed over. Only the
//! last [`History::LIMIT`] places are kept, and only in memory.

/// The places the window showed, in order, and which of them it shows now.
pub struct History<P> {
    places: Vec<P>,
    at: usize,
}

impl<P> Default for History<P> {
    fn default() -> Self {
        Self {
            places: Vec::new(),
            at: 0,
        }
    }
}

impl<P: PartialEq + Clone> History<P> {
    /// How many places it keeps: the oldest goes when one more is recorded.
    pub const LIMIT: usize = 50;

    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The window shows `place`: record it, unless the history is at it
    /// already. The places forward are dropped.
    pub fn visit(&mut self, place: P) {
        if self.places.get(self.at) == Some(&place) {
            return;
        }
        self.places.truncate(self.at + 1);
        self.places.push(place);
        if self.places.len() > Self::LIMIT {
            self.places.remove(0);
        }
        self.at = self.places.len() - 1;
    }

    /// Step to the nearest place before that `exists` and is not the place
    /// the history is at. `None`, and nothing moves, when there is none.
    pub fn back(&mut self, exists: impl Fn(&P) -> bool) -> Option<P> {
        let here = self.places.get(self.at)?;
        let to = self.places[..self.at]
            .iter()
            .rposition(|place| place != here && exists(place))?;
        self.at = to;
        self.places.get(to).cloned()
    }

    /// The same, towards the places Back left.
    pub fn forward(&mut self, exists: impl Fn(&P) -> bool) -> Option<P> {
        let here = self.places.get(self.at)?;
        let after = self.at + 1;
        let to = after
            + self.places[after..]
                .iter()
                .position(|place| place != here && exists(place))?;
        self.at = to;
        self.places.get(to).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A history that showed `places`, the last of them now.
    fn showed<P: PartialEq + Clone>(places: impl IntoIterator<Item = P>) -> History<P> {
        let mut history = History::new();
        for place in places {
            history.visit(place);
        }
        history
    }

    /// Every place still exists.
    fn all<P>(_: &P) -> bool {
        true
    }

    #[test]
    fn a_place_shown_twice_running_is_recorded_once() {
        let mut history = showed(["notes", "library", "library"]);
        assert_eq!(history.back(all), Some("notes"));
        assert_eq!(history.back(all), None);
    }

    #[test]
    fn back_then_forward_returns_to_where_it_was() {
        let mut history = showed(["notes", "library", "about"]);
        assert_eq!(history.back(all), Some("library"));
        assert_eq!(history.back(all), Some("notes"));
        assert_eq!(history.forward(all), Some("library"));
        assert_eq!(history.forward(all), Some("about"));
        assert_eq!(history.forward(all), None);
    }

    /// The place it went back to is the one it is at: shown again, it is not
    /// a new place, and the way forward stays.
    #[test]
    fn the_place_it_went_back_to_is_not_recorded_again() {
        let mut history = showed(["notes", "library"]);
        assert_eq!(history.back(all), Some("notes"));
        history.visit("notes");
        assert_eq!(history.forward(all), Some("library"));
    }

    #[test]
    fn a_new_place_after_going_back_drops_the_places_forward() {
        let mut history = showed(["notes", "library", "about"]);
        assert_eq!(history.back(all), Some("library"));
        history.visit("clips");
        assert_eq!(history.forward(all), None);
        assert_eq!(history.back(all), Some("library"));
        assert_eq!(history.forward(all), Some("clips"));
    }

    #[test]
    fn back_and_forward_skip_a_place_that_no_longer_exists() {
        let mut history = showed(["notes", "codex", "about"]);
        let listed = |place: &&str| *place != "codex";
        assert_eq!(history.back(listed), Some("notes"));
        assert_eq!(history.forward(listed), Some("about"));
        // Listed again, it is a place again.
        assert_eq!(history.back(all), Some("codex"));
    }

    /// With the place between them gone, the place before is the one it is
    /// at: there is nowhere to go, and nothing moves.
    #[test]
    fn back_skips_the_place_it_is_at() {
        let mut history = showed(["notes", "codex", "notes"]);
        let listed = |place: &&str| *place != "codex";
        assert_eq!(history.back(listed), None);
        assert_eq!(history.back(all), Some("codex"), "nothing moved");
    }

    /// And forward does: back at the first of the two, the other is no
    /// other place.
    #[test]
    fn forward_skips_the_place_it_is_at() {
        let mut history = showed(["notes", "codex", "notes"]);
        let listed = |place: &&str| *place != "codex";
        assert_eq!(history.back(all), Some("codex"));
        assert_eq!(history.back(all), Some("notes"));
        assert_eq!(history.forward(listed), None);
        assert_eq!(history.forward(all), Some("codex"), "nothing moved");
    }

    #[test]
    fn with_nothing_before_back_gives_none_and_forward_still_works() {
        let mut history = showed(["notes", "library"]);
        assert_eq!(history.back(all), Some("notes"));
        assert_eq!(history.back(all), None);
        assert_eq!(history.forward(all), Some("library"));
    }

    #[test]
    fn an_empty_history_gives_none_both_ways() {
        let mut history = History::<&str>::new();
        assert_eq!(history.back(all), None);
        assert_eq!(history.forward(all), None);
    }

    /// After three places more than it keeps, the first three are gone:
    /// going back as far as it goes ends on the fourth.
    #[test]
    fn it_keeps_the_last_places_up_to_its_limit() {
        let limit = History::<usize>::LIMIT;
        let mut history = showed(0..limit + 3);
        let mut oldest = None;
        let mut steps = 0;
        while let Some(place) = history.back(all) {
            oldest = Some(place);
            steps += 1;
        }
        assert_eq!(oldest, Some(3));
        assert_eq!(steps, limit - 1);
    }
}
