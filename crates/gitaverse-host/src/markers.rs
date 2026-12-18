//! The method and event markers of everything [`create_core`](crate::create_core) serves (port
//! of `methods.ts`): the read and app-state groups (`gitaverse-api`), local operations
//! (`gitaverse-api-local`), remotes (`-remote`), rewrites (`-rewrite`), hosting (`-hosting`),
//! productivity (`-productivity`), "Analyse with Claude" (`-analysis`, Rust addition), the architecture of a repository or folder, with its flows with Claude (`-architecture`, Rust
//! addition) and
//! maintenance (this crate). TS typed a client of every group
//! as `ApiClient<HostMethods, HostEvents>`; in Rust a call is typed by its marker
//! (`client.call::<methods::ReposOpen>(..)`), so `HostMethods` and `HostEvents` are these two
//! modules (rust-coding-standards.md §14.2).

/// Every method marker `create_core` serves (TS `HostMethods`).
pub mod methods {
    pub use crate::maintenance_methods::methods::*;
    pub use gitaverse_api::methods::*;
    pub use gitaverse_api_analysis::methods::*;
    pub use gitaverse_api_architecture::methods::*;
    pub use gitaverse_api_hosting::methods::*;
    pub use gitaverse_api_local::methods::*;
    pub use gitaverse_api_productivity::methods::*;
    pub use gitaverse_api_remote::methods::*;
    pub use gitaverse_api_rewrite::methods::*;
}

/// Every event marker `create_core` sends (TS `HostEvents`).
pub mod events {
    pub use gitaverse_api::events::*;
    pub use gitaverse_api_analysis::events::*;
    pub use gitaverse_api_architecture::events::*;
    pub use gitaverse_api_hosting::events::*;
    pub use gitaverse_api_local::events::*;
    pub use gitaverse_api_productivity::events::*;
    pub use gitaverse_api_remote::events::*;
    pub use gitaverse_api_rewrite::events::*;
}
