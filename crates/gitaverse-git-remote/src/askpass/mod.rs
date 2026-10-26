//! The askpass bridge (port of `remote/askpass-bridge.ts`): prompt classification, the helper
//! program and the bridge with its sessions.

mod bridge;
mod helper;
mod prompt;

pub use bridge::{
    AskpassBridge, AskpassBridgeDeps, AskpassBridgeSession, AskpassRuntime, TaskSpawner,
    launcher_script,
};
pub use helper::{ASKPASS_SOCKET_ENV, ASKPASS_TIMEOUT_ENV, ASKPASS_TOKEN_ENV, run_askpass_helper};
pub use prompt::classify_prompt;
