# gitaverse-ui-macos-pen parity

Rust-only (no TypeScript package): the AppKit pen monitor of Imagination (feature F-194, `docs/documentation/imagination.md`), the one crate of the workspace allowed unsafe code ([ADR-0008](../../docs/management/decisions/0008-macos-pen-unsafe-exception.md)). It has no TS test file rows.

| Rust item | What it does | Tests |
| --- | --- | --- |
| `TabletEvent`, `PointEvent`, `ProximityEvent`, `device_type` | the tablet data of an `NSEvent`, copied as AppKit reports it (compiled on every platform); `TabletEvent::OtherWindow` is a tablet sample addressed to another window, or to none, reported without its data so that it is counted, not used | used by `gitaverse-ui-imagination`'s `pressure::appkit` tests on synthetic events |
| `LocalMonitor` (macOS) | installs `+[NSEvent addLocalMonitorForEventsMatchingMask:handler:]` for GPUI's window (from raw-window-handle's `ns_view`), reports the tablet data of left-button, hover, `tabletPoint` and `tabletProximity` events (a tablet sample whose window number is not the view's, or that has no window, as `OtherWindow`), returns every event unchanged, and removes the monitor on drop | none automated: type-checked and linted for `aarch64-apple-darwin` from Linux; the manual test plan is in `crates/gitaverse-ui-imagination/README.md`. What the imagination crate does with the events (a plain mouse event mid-stroke kept, the event tally and trace, `OtherWindow` counted only, the live pressure) is tested there on synthetic events (`pressure::appkit`). Coalescing is restored by the `Coalescing` guard that every `LocalMonitor` holds, so it comes back on every drop (the editor closing, the window closing) |

Deviation from the workspace rules: `[lints]` is a copy of `[workspace.lints]` with `unsafe_code = "deny"` instead of `forbid` and clippy's `undocumented_unsafe_blocks`, `multiple_unsafe_ops_per_block` and `unnecessary_safety_comment` added; keep it in step with the workspace table.
