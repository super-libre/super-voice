// SPDX-License-Identifier: GPL-3.0-only
//! What the menu bar item's menu offers, with no UI library in it: the
//! status lines' words, and each setting it lets the user pick. The front
//! end draws the menu from this and hands back the [`Pick`] an item stands
//! for.

use super::Feature;
use super::frame::Size;
use super::palette::Palette;
use super::phase::FeatureState;
use super::settings::MenuBarSettings;
use super::styles::Style;
use super::working::Animation;

/// The key of the item that opens the app's window.
pub const OPEN: &str = "menu-bar-open";

/// The key of the item that quits the app.
pub const QUIT: &str = "menu-bar-quit";

/// One choice the menu offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Style(Style),
    Animation(Animation),
    Palette(Palette),
    Size(Size),
    /// Turn the visualization on or off.
    ShowVisualization,
}

impl Pick {
    /// Every choice, in the menu's order: each submenu's, then the toggle.
    /// A choice's place here is its [`Self::index`].
    #[must_use]
    pub fn all() -> Vec<Pick> {
        SUBMENUS
            .into_iter()
            .flat_map(Submenu::picks)
            .chain([Pick::ShowVisualization])
            .collect()
    }

    /// The choice's place in [`Self::all`], which a menu item can carry as a
    /// plain number and give back to [`Self::from_index`].
    ///
    /// # Panics
    ///
    /// Never: [`Self::all`] holds every choice, which the tests check.
    #[must_use]
    pub fn index(self) -> usize {
        Self::all()
            .iter()
            .position(|pick| *pick == self)
            .expect("every pick is in the list")
    }

    /// The choice at `index` in [`Self::all`], if there is one.
    #[must_use]
    pub fn from_index(index: usize) -> Option<Self> {
        Self::all().get(index).copied()
    }

    /// The key of the choice's words.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Pick::Style(Style::CenteredBars) => "menu-bar-style-centered-bars",
            Pick::Style(Style::Equalizer) => "menu-bar-style-equalizer",
            Pick::Style(Style::Pulse) => "menu-bar-style-pulse",
            Pick::Style(Style::Waveform) => "menu-bar-style-waveform",
            Pick::Animation(Animation::Droplet) => "menu-bar-animation-droplet",
            Pick::Animation(Animation::Comet) => "menu-bar-animation-comet",
            Pick::Animation(Animation::Dots) => "menu-bar-animation-dots",
            Pick::Palette(palette) => palette_key(palette),
            Pick::Size(Size::Small) => "menu-bar-size-small",
            Pick::Size(Size::Medium) => "menu-bar-size-medium",
            Pick::Size(Size::Large) => "menu-bar-size-large",
            Pick::ShowVisualization => "menu-bar-show-visualization",
        }
    }

    /// Whether `settings` hold this choice: the item has a checkmark.
    #[must_use]
    pub fn is_chosen(self, settings: &MenuBarSettings) -> bool {
        match self {
            Pick::Style(style) => settings.style == style,
            Pick::Animation(animation) => settings.animation == animation,
            Pick::Palette(palette) => settings.palette == palette,
            Pick::Size(size) => settings.size == size,
            Pick::ShowVisualization => settings.show_visualization,
        }
    }

    /// Make this choice in `settings`. The toggle flips.
    pub fn apply(self, settings: &mut MenuBarSettings) {
        match self {
            Pick::Style(style) => settings.style = style,
            Pick::Animation(animation) => settings.animation = animation,
            Pick::Palette(palette) => settings.palette = palette,
            Pick::Size(size) => settings.size = size,
            Pick::ShowVisualization => settings.show_visualization ^= true,
        }
    }
}

fn palette_key(palette: Palette) -> &'static str {
    match palette {
        Palette::Accent => "menu-bar-palette-accent",
        Palette::Sunset => "menu-bar-palette-sunset",
        Palette::Synthwave => "menu-bar-palette-synthwave",
        Palette::Nebula => "menu-bar-palette-nebula",
        Palette::Aurora => "menu-bar-palette-aurora",
        Palette::Candy => "menu-bar-palette-candy",
        Palette::Glacier => "menu-bar-palette-glacier",
        Palette::Rose => "menu-bar-palette-rose",
        Palette::EmberAndAsh => "menu-bar-palette-ember-and-ash",
        Palette::CitrusAndSea => "menu-bar-palette-citrus-and-sea",
        Palette::Harbor => "menu-bar-palette-harbor",
        Palette::FernAndPlum => "menu-bar-palette-fern-and-plum",
        Palette::Graphite => "menu-bar-palette-graphite",
    }
}

/// A submenu of choices, of which one is checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Submenu {
    Style,
    Animation,
    Colors,
    Size,
}

/// The submenus, top to bottom.
pub const SUBMENUS: [Submenu; 4] = [
    Submenu::Style,
    Submenu::Animation,
    Submenu::Colors,
    Submenu::Size,
];

impl Submenu {
    /// The key of the submenu's title.
    #[must_use]
    pub fn title(self) -> &'static str {
        match self {
            Submenu::Style => "menu-bar-style",
            Submenu::Animation => "menu-bar-animation",
            Submenu::Colors => "menu-bar-colors",
            Submenu::Size => "menu-bar-size",
        }
    }

    /// The submenu's choices, top to bottom.
    pub fn picks(self) -> impl Iterator<Item = Pick> {
        let picks: Vec<Pick> = match self {
            Submenu::Style => Style::all().map(Pick::Style).to_vec(),
            Submenu::Animation => Animation::all().map(Pick::Animation).to_vec(),
            Submenu::Colors => Palette::all().map(Pick::Palette).to_vec(),
            Submenu::Size => Size::all().map(Pick::Size).to_vec(),
        };
        picks.into_iter()
    }
}

/// The key of `feature`'s status line, which takes the state's words as
/// `$state`.
#[must_use]
pub fn status_key(feature: Feature) -> &'static str {
    match feature {
        Feature::Stt => "menu-bar-stt-status",
        Feature::Tts => "menu-bar-tts-status",
    }
}

/// The key of `state`'s words.
#[must_use]
pub fn state_key(state: FeatureState) -> &'static str {
    match state {
        FeatureState::Ready => "menu-bar-state-ready",
        FeatureState::Listening => "menu-bar-state-listening",
        FeatureState::Transcribing => "menu-bar-state-transcribing",
        FeatureState::Preparing => "menu-bar-state-preparing",
        FeatureState::Speaking => "menu-bar-state-speaking",
    }
}

#[cfg(test)]
mod tests;
