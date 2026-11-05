# ADR-0008: Pen pressure on macOS, the first exception to "no unsafe code"

- **Status:** Proposed (implemented and type-checked for macOS from Linux; not yet run on a Mac with a tablet)
- **Date:** 2026-11-05

## Context

Imagination (F-194) draws with pen pressure and tilt. GPUI (gpui-pre 0.3.9) delivers a Wacom pen as plain mouse events: its macOS backend reads `locationInWindow`, the button and the modifiers of each `NSEvent` and drops the tablet data (`pressure`, `tilt`, `pointingDeviceType`). `MousePressureEvent` is only the Force Touch trackpad. On X11 the crate reads pressure through an `XInput2` side channel in safe Rust (x11rb), but there is no such channel on macOS: the tablet data exists only in the `NSEvent`s of the app's own event loop.

AppKit lets an app watch its own events without patching GPUI: an `NSEvent` local monitor (`+[NSEvent addLocalMonitorForEventsMatchingMask:handler:]`) is called with each event before it is dispatched, and returns the event unchanged, so GPUI still receives it. The Objective-C bindings for it (objc2, objc2-app-kit, block2) are already in `Cargo.lock` through GPUI's macOS backend. Three calls need `unsafe`:

- turning raw-window-handle's `ns_view` pointer into an `&NSView` (to find GPUI's window);
- installing the monitor (objc2 marks it unsafe because the handler must return a valid event pointer) and removing it;
- reading the `NSEvent` the handler is given as a `NonNull<NSEvent>`.

The workspace forbids unsafe code (`unsafe_code = "forbid"`, rust-coding-standards.md §2), and that section says an exception for a platform API needs an ADR and its own crate.

## Options considered

1. **Patch GPUI** to forward pressure and tilt in its mouse events. The right long-term fix, but it means a fork of a pinned `gpui-pre` snapshot (ADR-0004 revision policy) for one feature.
2. **Keep simulating pressure on macOS.** No unsafe code, but no pressure, tilt or eraser on the platform where tablets are most common.
3. **A local monitor in a small crate of its own** that is allowed unsafe code, with everything that does not touch AppKit kept in safe code where it can be tested on Linux.

## Decision

Option 3. The new crate `gitaverse-ui-macos-pen`:

- holds only the monitor (`LocalMonitor`, installed for GPUI's window and removed on drop) and the plain event types it reports (`TabletEvent`). On other platforms it holds only the types;
- does not use `[lints] workspace = true`. Its `[lints]` table is the workspace's with `unsafe_code` lowered from `forbid` to `deny`, plus clippy's `undocumented_unsafe_blocks`, `multiple_unsafe_ops_per_block` and `unnecessary_safety_comment`. Each function that holds unsafe code has its own `#[expect(unsafe_code, reason = "...")]`, and each unsafe block has one operation and a `// SAFETY:` comment;
- reads only the `NSEvent` accessors valid for each event's type and subtype, because AppKit raises an Objective-C exception for the others and an exception cannot unwind through Rust;
- takes objc2 0.6.5, objc2-app-kit 0.3.2 and block2 0.6.2, the versions GPUI's macOS backend already uses (no new crate in the lock file), as macOS-only dependencies.

`gitaverse-ui-imagination` keeps `unsafe_code = "forbid"`. Its `pressure::appkit` module converts the reported events (flipped y, backing scale, tilt, proximity, the eraser end) and is unit-tested on Linux; `pressure::macos` connects it to the monitor.

## Consequences

- The workspace has one crate with unsafe code, about 20 lines of it. Any other unsafe code still needs its own ADR.
- The crate's lint table must be kept in step with `[workspace.lints]` by hand.
- When GPUI forwards tablet data itself, the crate and this ADR can be retired.
- It cannot be run in CI without a tablet; the README of `gitaverse-ui-imagination` has a manual test plan.
