# ADR-0008: Pen pressure on macOS, the first exception to "no unsafe code"

- **Status:** Proposed (implemented; real strokes have been drawn through it on a Mac with a Wacom One 14, and its manual test plan has not been run in full); amended on 2026-12-01 (the tablet point's own pressure, read from the event's `CGEvent`) and on 2026-12-02 (that pressure is used only while it agrees with `NSEvent`'s)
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

- holds only the monitor (`LocalMonitor`, installed for GPUI's window and removed on drop) and the plain event types it reports (`TabletEvent`). On other platforms it holds only the types. *Amended 2026-12-01:* and one pure function on those types, `pen_pressure`, which says which of a tablet point's two pressures is the pen's (below); it is compiled and tested on every platform. *Amended 2026-12-02:* with `pressure_choice`, which names the choice (`PressureChoice`), and `MOUSE_PRESSURE_STEP`, the step of the 8-bit pressure it is made by, pure as well;
- does not use `[lints] workspace = true`. Its `[lints]` table is the workspace's with `unsafe_code` lowered from `forbid` to `deny`, plus clippy's `undocumented_unsafe_blocks`, `multiple_unsafe_ops_per_block` and `unnecessary_safety_comment`. Each function that holds unsafe code has its own `#[expect(unsafe_code, reason = "...")]`, and each unsafe block has one operation and a `// SAFETY:` comment;
- reads only the `NSEvent` accessors valid for each event's type and subtype, because AppKit raises an Objective-C exception for the others and an exception cannot unwind through Rust. *Amended 2026-12-01:* for a tablet point (a tablet-point event, or a mouse event with the tablet-point subtype) it also reads the tablet point's own pressure from the event's `CGEvent`: `-[NSEvent CGEvent]`, then the double field `kCGTabletEventPointPressure` (19, "the tablet pen pressure" of `CGEventTypes.h`). The reason is that `NSEvent`'s `pressure` answers, for a pen's mouse events, with the mouse event's pressure whenever that is not 0, and macOS keeps that one in 8 bits (`NXEventData.mouse.pressure`) while the tablet point's own has 16 (`NXTabletPointData.pressure`). Measured on macOS 27.0.1 on events built with Core Graphics and never posted: a tablet point at 0.123456 with a mouse pressure of 0.654321 gives `pressure` 166/255 and the field 8090/65535; with the mouse pressure at 0, `pressure` gives the field's value. The crate reports both, and `pen_pressure` takes the tablet point's own when it is above 0 and `NSEvent`'s otherwise. *Amended 2026-12-02:* it takes the tablet point's own only while that is also the same press as `NSEvent`'s, read finer: the two at most one step of the 8-bit pressure (1/255) apart, or `NSEvent`'s at 0. Farther apart, a driver shapes the two pressures differently, and `NSEvent`'s, which the app drew with before this amendment, is kept (`PressureChoice::Apart`; `gitaverse-ui-imagination` counts such samples in the status line and marks them in the pen trace). No pen was at hand to show that a driver fills both fields with one press, so the reading was made unable to change how a pen responds: wherever `NSEvent` has a pressure, the pen's is within one 8-bit step of it. Neither call raises for any event, and both are safe functions of objc2-app-kit and objc2-core-graphics, so the crate's unsafe code is the same three calls;
- takes objc2 0.6.5, objc2-app-kit 0.3.2 and block2 0.6.2, the versions GPUI's macOS backend already uses (no new crate in the lock file), as macOS-only dependencies. *Amended 2026-12-01:* and objc2-core-graphics 0.3.2 (features `CGEvent`, the field accessors, and `CGEventTypes`, the field numbers; objc2-app-kit's `objc2-core-graphics` feature gives `NSEvent` its `CGEvent` accessor), with objc2-core-foundation 0.3.2 as a development dependency for the `CGPoint` of the tests' events. Both were in the lock file already, as dependencies of objc2-app-kit.

`gitaverse-ui-imagination` keeps `unsafe_code = "forbid"`. Its `pressure::appkit` module converts the reported events (flipped y, backing scale, tilt, proximity, the eraser end) and is unit-tested on Linux; `pressure::macos` connects it to the monitor.

## Consequences

- The workspace has one crate with unsafe code, about 20 lines of it. Any other unsafe code still needs its own ADR.
- The crate's lint table must be kept in step with `[workspace.lints]` by hand.
- When GPUI forwards tablet data itself, the crate and this ADR can be retired.
- It cannot be run in CI without a tablet; the README of `gitaverse-ui-imagination` has a manual test plan. *Amended 2026-12-01:* the monitor's reader is now tested on macOS without a tablet (`cargo test -p gitaverse-ui-macos-pen`), on `CGEvent`s built as a tablet driver builds them and turned into `NSEvent`s; it needs no window and posts no event. Those tests take turns under one lock, each in its own autorelease pool: AppKit builds the `NSEvent` with Carbon event calls that are not safe on several threads at once (run in parallel, the test binary crashed in about one run of fifteen), while the application reads its events on the main thread only. The monitor's installation, the window lookup and what a real driver puts into its events still need the manual plan: whether a driver fills the tablet point with finer pressures than the mouse event is shown, stroke by stroke, by the Pen popover's "Last stroke" line and by the pen trace. *Amended 2026-12-02:* and whether it fills it with the same press, by the status line's count of events "with pressures apart" and the trace rows marked `apart`.
