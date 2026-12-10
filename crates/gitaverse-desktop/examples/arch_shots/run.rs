//! One run of the harness: what it is asked for, which states it takes and what it wrote.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Arc;

use gitaverse_desktop::WINDOW_SIZE;
use gitaverse_ui_model::AppState;
use gitaverse_ui_model::architecture::ArchDocument;
use gpui::{Bounds, Pixels};

use crate::table::{STATES, Scene, State};

/// What a run is asked for (the command line, less what only `main` reads).
#[derive(Clone)]
pub(crate) struct Config {
    /// `--size`: the whole set at this window size instead of the app's.
    pub(crate) size: Option<(f32, f32)>,
    /// `--model`: the saved model of the gitaverse pictures.
    pub(crate) model: Option<Arc<ArchDocument>>,
    /// `--root`: where that model's cited lines are read.
    pub(crate) root: PathBuf,
    /// `--only`: name prefixes; empty takes every state.
    pub(crate) only: Vec<String>,
}

impl Config {
    /// The window a scene opens, in points.
    pub(crate) fn window(&self, scene: Scene) -> (f32, f32) {
        scene
            .fixed_size()
            .or(self.size)
            .unwrap_or((WINDOW_SIZE.0, WINDOW_SIZE.1))
    }

    /// Whether this run takes `state` at all (before `--only`).
    pub(crate) fn has(&self, state: &State) -> bool {
        let model =
            !matches!(state.scene, Scene::Model | Scene::ModelLarge) || self.model.is_some();
        let sized = self.size.is_none() || state.scene.fixed_size().is_none();
        model && sized
    }

    /// Whether this run writes `state`'s picture.
    pub(crate) fn wants(&self, state: &State) -> bool {
        self.has(state)
            && (self.only.is_empty()
                || self.only.iter().any(|p| state.name.starts_with(p.as_str())))
    }

    /// The file name of `state`'s picture, without `.png`: its name, and the window size when
    /// `--size` gave one.
    pub(crate) fn file_name(&self, state: &State) -> String {
        match self.size {
            Some((w, h)) => format!("{}-{w}x{h}", state.name),
            None => state.name.to_owned(),
        }
    }

    /// The states this run writes, in order.
    pub(crate) fn states(&self) -> Vec<&'static State> {
        STATES.iter().filter(|s| self.wants(s)).collect()
    }

    /// The scenes this run opens, in order, each once.
    pub(crate) fn scenes(&self) -> Vec<Scene> {
        let mut scenes: Vec<Scene> = Vec::new();
        for state in self.states() {
            if !scenes.contains(&state.scene) {
                scenes.push(state.scene);
            }
        }
        scenes
    }
}

/// One picture written.
pub(crate) struct Capture {
    /// The state's name.
    pub(crate) state: &'static State,
    /// The file.
    pub(crate) path: PathBuf,
    /// The window's size in points.
    pub(crate) window: (f32, f32),
    /// The window's scale factor.
    pub(crate) scale: f32,
    /// The picture's size in pixels.
    pub(crate) pixels: (u32, u32),
    /// Whether every pixel has the same colour.
    pub(crate) flat: bool,
    /// The toasts on screen.
    pub(crate) toasts: usize,
}

/// Debug selectors and the window bounds found for each (`None`: not drawn).
pub(crate) type Found = Vec<(String, Option<Bounds<Pixels>>)>;

/// What names the debug selectors to measure, from the store's state at the target.
pub(crate) type Selectors = Box<dyn Fn(&AppState) -> Vec<String>>;

/// Selectors asked for in states of one scene, and their window bounds once each state is
/// reached.
pub(crate) struct Target {
    /// The states' names.
    pub(crate) states: Vec<&'static str>,
    /// The debug selectors, from the state as it is then.
    pub(crate) selectors: Selectors,
    /// What was found, by state, in the order the scene reached them.
    pub(crate) found: Vec<(&'static str, Found)>,
}

/// What the drivers do at a state.
pub(crate) enum Mode {
    /// Write the picture to this folder.
    Capture(PathBuf),
    /// Read the bounds of the target's selectors.
    Measure(RefCell<Target>),
}

/// A run: its configuration, what it does at each state, and what it wrote.
pub(crate) struct Run {
    /// What it is asked for.
    pub(crate) cfg: Config,
    /// Capture or measure.
    pub(crate) mode: Mode,
    /// The pictures written, in order.
    pub(crate) captures: RefCell<Vec<Capture>>,
}

impl Run {
    /// The state named `name`, which the scene's code must name from the table.
    pub(crate) fn state(name: &str) -> &'static State {
        crate::table::state(name).unwrap_or_else(|| panic!("{name} is not in the table of states"))
    }
}
