//! Fakes of the flows' dependencies for the unit tests: analysis settings a test can change and
//! a random source that counts.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Mutex, PoisonError};

use gitaverse_app_analysis::{AnalysisSettings, AnalysisSettingsSource};
use gitaverse_kernel::Result;
use gitaverse_ports::SecureRandomPort;

/// Analysis settings a test sets (the defaults: analysis on, the Claude Code backend).
#[derive(Default)]
pub(crate) struct FixedAnalysis(pub(crate) Mutex<AnalysisSettings>);

impl FixedAnalysis {
    /// Changes the settings.
    pub(crate) fn set(&self, f: impl FnOnce(&mut AnalysisSettings)) {
        f(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner));
    }
}

impl AnalysisSettingsSource for FixedAnalysis {
    fn read(&self, _repo_path: &str) -> AnalysisSettings {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// Random bytes: every byte of the n-th call is n (from 1).
#[derive(Default)]
pub(crate) struct CountingRandom(AtomicU8);

impl SecureRandomPort for CountingRandom {
    fn bytes(&self, length: usize) -> Result<Vec<u8>> {
        let n = self.0.fetch_add(1, Ordering::SeqCst).wrapping_add(1);
        Ok(vec![n; length])
    }
}
