//! The GPUI spike of ADR-0004, kept as a benchmark (ADR-0006).
//!
//! Always run it on a virtual display, never on the user's screen, and in release mode:
//!
//! ```text
//! xvfb-run -a -s "-screen 0 1920x1080x24" \
//!   cargo run --release -p gitaverse-desktop --example gpui_spike -- <mode> [options]
//! ```
//!
//! Modes:
//!
//! - `graph --repo <dir> [--commits 100000] [--preset universe|overview|dense] [--frames 600]`:
//!   generates (once) a synthetic history in `<dir>` with `git fast-import`, loads it through
//!   the in-process core (`create_core`, `repos.open`, `graph.open`, `graph.rows`, so the lane
//!   layout is `gitaverse-graph`'s), paints it as the Universe (stars and lanes) and pans it
//!   with wheel events, then jumps across the whole history.
//! - `diff [--lines 10000] [--frames 600]`: a 10,000-line file as a full-context unified diff
//!   with word highlights and no syntax highlighting, in our `uniform_list` view.
//! - `kit-diff [--lines 10000] [--frames 600]`: the same change in GPUI Kit's `Diff`.
//! - `startup`: the desktop window of `gitaverse` (store, theme, fonts, GPUI Kit); reports the
//!   time from `main` to the first frame and the memory then.
//!
//! Options of every mode: `--data <dir>` (the core's app-data directory, default a temporary
//! one), `--hold <seconds>` (stay open after the benchmark, for an accessibility client) and
//! `--dump-a11y <file>` (write GPUI's accessibility tree, `Window::debug_a11y_tree_json`, before
//! quitting; it is empty unless an assistive technology activated accessibility). `graph` also
//! takes `--walk <n>`: focus the viewport and move the selected commit `n` times, 1.5 s apart.
//!
//! Output: `key=value` report lines on stdout (`load`, `first_frame`, `phase`, `memory`,
//! `pss_top_mb`, `gpu`). Results and how to read them: ADR-0006.
//!
//! - **Renderer.** Xvfb has no DRI3, so a GPU driver presents through a slow copy path (about
//!   31 fps on NVIDIA, whatever the content). `VK_DRIVER_FILES=/usr/share/vulkan/icd.d/lvp_icd.json`
//!   selects lavapipe (Vulkan on the CPU), which keeps the 16 ms refresh and is the reference
//!   renderer of the nightly benchmark.
//! - **Accessibility.** `a11y/a11y_orca.sh` runs the example with Orca on a private Xvfb display
//!   inside `dbus-run-session` (its own AT-SPI bus) and `a11y/atspi_dump.py` prints the AT-SPI
//!   tree, e.g. `dbus-run-session -- a11y/a11y_orca.sh target/release/examples/gpui_spike
//!   <out-prefix> graph --repo <dir> --frames 0 --hold 30 --walk 12`.
#![expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::many_single_char_names,
    reason = "benchmark geometry and statistics: pixel floats, row indices and short geometric names (x, y, g, d)"
)]

mod diff;
mod graph;
mod repo;
mod stats;

use std::cell::{Cell, RefCell};
use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gitaverse_desktop::{DesktopWindow, background_spawner};
use gitaverse_host::{CoreOptions, create_core};
use gitaverse_ui_model::{AppState, AppStore, StoreDeps, ThemeKind};
use gitaverse_ui_theme::StoreHandle;
use gpui::{
    App, AppContext as _, AsyncWindowContext, Bounds, Modifiers, MouseMoveEvent, Pixels,
    PlatformInput, Point, ScrollDelta, ScrollStrategy, ScrollWheelEvent, TitlebarOptions,
    TouchPhase, UniformListScrollHandle, Window, WindowBounds, WindowOptions, point, px, size,
};
use gpui_component::diff::{DiffFile, DiffInlineUnit, DiffLinePosition, DiffSide, DiffState};

use crate::stats::{FrameStats, Probe, Rng, gpu_line, memory_line, ms, pss_breakdown};

#[derive(Debug, Clone)]
struct Args {
    mode: String,
    repo: Option<PathBuf>,
    data: Option<PathBuf>,
    commits: u32,
    preset: String,
    frames: u32,
    lines: usize,
    hold: u64,
    walk: u32,
    dump_a11y: Option<PathBuf>,
}

impl Args {
    fn parse() -> Result<Self, String> {
        let mut it = std::env::args().skip(1);
        let mut a = Self {
            mode: it
                .next()
                .ok_or("missing mode: graph, diff, kit-diff or startup")?,
            repo: None,
            data: None,
            commits: 100_000,
            preset: "universe".to_owned(),
            frames: 600,
            lines: 10_000,
            hold: 0,
            walk: 0,
            dump_a11y: None,
        };
        while let Some(flag) = it.next() {
            let value = it.next().ok_or(format!("{flag} needs a value"))?;
            let num = |v: &str| v.parse::<u64>().map_err(|e| format!("{flag}: {e}"));
            match flag.as_str() {
                "--repo" => a.repo = Some(value.into()),
                "--data" => a.data = Some(value.into()),
                "--commits" => a.commits = u32::try_from(num(&value)?).unwrap_or(u32::MAX),
                "--preset" => a.preset = value,
                "--frames" => a.frames = u32::try_from(num(&value)?).unwrap_or(u32::MAX),
                "--lines" => a.lines = usize::try_from(num(&value)?).unwrap_or(usize::MAX),
                "--hold" => a.hold = num(&value)?,
                "--walk" => a.walk = u32::try_from(num(&value)?).unwrap_or(u32::MAX),
                "--dump-a11y" => a.dump_a11y = Some(value.into()),
                other => return Err(format!("unknown option {other}")),
            }
        }
        Ok(a)
    }
}

fn say(line: &str) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

const WINDOW: (f32, f32) = (1280.0, 800.0);

fn window_options(title: &str, cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(WINDOW.0), px(WINDOW.1)),
            cx,
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some(title.to_owned().into()),
            ..TitlebarOptions::default()
        }),
        ..WindowOptions::default()
    }
}

fn main() -> ExitCode {
    let t0 = Instant::now();
    let args = match Args::parse() {
        Ok(a) => a,
        Err(e) => {
            say(&format!("error={e}"));
            return ExitCode::from(2);
        }
    };
    let failed = Rc::new(Cell::new(false));
    let failed_in_app = Rc::clone(&failed);
    gpui_platform::application().run(move |cx| {
        let platform = t0.elapsed();
        gitaverse_ui_theme::init(cx, ThemeKind::Dark);
        let themed = t0.elapsed();
        say(&format!(
            "init platform_ms={:.1} theme_fonts_kit_ms={:.1}",
            ms(platform),
            ms(themed.saturating_sub(platform))
        ));
        let started = match args.mode.as_str() {
            "graph" => start_graph(&args, cx),
            "diff" | "kit-diff" => start_diff(&args, cx),
            "startup" => start_desktop(t0, cx),
            other => Err(format!("unknown mode {other}")),
        };
        if let Err(e) = started {
            say(&format!("error={e}"));
            failed_in_app.set(true);
            cx.quit();
        }
    });
    if failed.get() {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// `startup`: the `gitaverse` window as `gitaverse_desktop::run` opens it.
fn start_desktop(t0: Instant, cx: &mut App) -> Result<(), String> {
    let store = AppStore::with_state(
        AppState::start_screen(),
        StoreDeps {
            clock: Arc::new(gitaverse_adapter_os::SystemClock::new()),
            bridge: None,
            spawn: background_spawner(cx),
        },
    );
    let opened = t0.elapsed();
    cx.open_window(window_options("Gitaverse", cx), move |window, cx| {
        let handle = cx.new(|cx| StoreHandle::new(store, cx));
        window.on_next_frame(move |_, cx| {
            say(&format!(
                "first_frame mode=startup main_to_first_frame_ms={:.1} window_to_first_frame_ms={:.1}",
                ms(t0.elapsed()),
                ms(t0.elapsed().saturating_sub(opened))
            ));
            say(&memory_line("startup"));
            say(&pss_breakdown(12));
            cx.quit();
        });
        let files = Arc::new(
            gitaverse_ui_model::imagination::MemoryImaginationFs::new(),
        );
        let view = cx.new(|cx| DesktopWindow::new(handle, files, window, cx));
        cx.new(|cx| gpui_component::Root::new(view, window, cx))
    })
    .map(|_| ())
    .map_err(|e| format!("open window: {e}"))
}

/// The benchmark driver. Input comes from a timer, independent of frames, as from a real
/// wheel or trackpad: a wheel event every 8 ms while panning (faster than the 16 ms refresh,
/// so every frame has new input), then a jump across the whole content every 16 ms. The view's
/// probe logs every drawn frame.
struct Bench {
    probe: Rc<Probe>,
    /// Pan duration, in frames at 60 Hz (the jump phase lasts half as long).
    frames: u32,
    at: Point<Pixels>,
    delta: Point<Pixels>,
    jump: Jump,
    finish: Finish,
}

/// A jump across the whole content (a scrollbar drag).
type Jump = Rc<dyn Fn(&mut Window, &mut App, &mut Rng)>;
/// What runs after the benchmark phases.
type Finish = Box<dyn FnOnce(&mut Window, &mut App)>;
/// What runs instead of `cx.quit()` (disposing the core first).
type BeforeQuit = Box<dyn FnOnce(&mut App)>;

#[derive(Clone, Copy)]
enum Input {
    Pan,
    Jump,
}

async fn drive(
    cx: &mut AsyncWindowContext,
    b: &Bench,
    rng: &mut Rng,
    input: Input,
    length: Duration,
) {
    let period = match input {
        Input::Pan => Duration::from_micros(8_333),
        Input::Jump => Duration::from_micros(16_667),
    };
    let end = Instant::now() + length;
    while Instant::now() < end {
        cx.background_executor().timer(period).await;
        let _ = cx.update(|window, cx| match input {
            Input::Pan => {
                window.dispatch_event(
                    PlatformInput::ScrollWheel(ScrollWheelEvent {
                        position: b.at,
                        delta: ScrollDelta::Pixels(b.delta),
                        modifiers: Modifiers::default(),
                        touch_phase: TouchPhase::Moved,
                    }),
                    cx,
                );
            }
            Input::Jump => (b.jump)(window, cx, rng),
        });
    }
}

/// Runs the phases on `window` (after a mouse move to `at`, so hit testing sees the pointer).
fn run_bench(window: &mut Window, cx: &mut App, bench: Bench) {
    window.dispatch_event(
        PlatformInput::MouseMove(MouseMoveEvent {
            position: bench.at,
            pressed_button: None,
            modifiers: Modifiers::default(),
        }),
        cx,
    );
    window
        .spawn(cx, async move |cx| {
            let mut rng = Rng::new(42);
            let pan = Duration::from_secs_f64(f64::from(bench.frames) / 60.0);
            if bench.frames > 0 {
                drive(cx, &bench, &mut rng, Input::Pan, Duration::from_millis(500)).await;
                bench.probe.take();
                drive(cx, &bench, &mut rng, Input::Pan, pan).await;
                say(&FrameStats::from_log(&bench.probe.take()).report("pan"));
                drive(cx, &bench, &mut rng, Input::Jump, pan / 2).await;
                say(&FrameStats::from_log(&bench.probe.take()).report("jump"));
            }
            let Bench { finish, .. } = bench;
            let _ = cx.update(move |window, cx| finish(window, cx));
        })
        .detach();
}

/// After the benchmark: memory, then `--hold`, the accessibility dump and quit.
fn finish(args: &Args, label: &'static str, before_quit: Option<BeforeQuit>) -> Finish {
    let hold = Duration::from_secs(args.hold);
    let dump = args.dump_a11y.clone();
    Box::new(move |window, cx| {
        say(&memory_line(label));
        say(&pss_breakdown(12));
        say(&gpu_line());
        window
            .spawn(cx, async move |cx| {
                if !hold.is_zero() {
                    cx.background_executor().timer(hold).await;
                }
                let _ = cx.update(|window, cx| {
                    say(&format!("a11y active={}", window.is_a11y_active()));
                    if let Some(path) = &dump {
                        let json = window.debug_a11y_tree_json().unwrap_or_default();
                        let _ = std::fs::write(path, &json);
                        say(&format!("a11y dump_bytes={}", json.len()));
                    }
                    say(&memory_line(&format!("{label}-end")));
                    match before_quit {
                        Some(f) => f(cx),
                        None => cx.quit(),
                    }
                });
            })
            .detach();
    })
}

/// `--walk <n>`: focuses the graph viewport, selects the newest commit, then moves the
/// selection one commit back every 1.5 s, `n` times (what a screen reader user does with the
/// arrow keys), while `finish` holds the window open.
fn walk_then(steps: u32, view: gpui::Entity<graph::GraphView>, finish: Finish) -> Finish {
    Box::new(move |window, cx| {
        if steps > 0 {
            let focus = view.read(cx).focus.clone();
            window.focus(&focus, cx);
            view.update(cx, |v, cx| {
                v.select(0);
                cx.notify();
            });
            let walker = view.clone();
            window
                .spawn(cx, async move |cx| {
                    for _ in 0..steps {
                        cx.background_executor()
                            .timer(Duration::from_millis(1500))
                            .await;
                        let _ = cx.update(|_, cx| {
                            walker.update(cx, |v, cx| {
                                v.select(v.selected.unwrap_or(0) + 1);
                                cx.notify();
                            });
                        });
                    }
                })
                .detach();
        }
        finish(window, cx);
    })
}

fn start_graph(args: &Args, cx: &mut App) -> Result<(), String> {
    let geometry = graph::Geometry::preset(&args.preset)
        .ok_or_else(|| format!("unknown preset {}", args.preset))?;
    let repo_dir = args.repo.clone().ok_or("graph needs --repo <dir>")?;
    if let Some(took) = repo::ensure_repo(&repo_dir, args.commits)? {
        say(&format!(
            "repo generated commits={} ms={:.0}",
            args.commits,
            ms(took)
        ));
    }
    let data_dir = args
        .data
        .clone()
        .unwrap_or_else(|| std::env::temp_dir().join("gitaverse-spike-data"));
    let args = args.clone();
    let probe = Rc::new(Probe::default());
    let view_probe = Rc::clone(&probe);
    let handle = cx
        .open_window(window_options("Gitaverse graph spike", cx), move |_, cx| {
            cx.new(|cx| graph::GraphView {
                selected: None,
                focus: cx.focus_handle(),
                data: None,
                geometry,
                pan: point(0.0, 0.0),
                status: "Loading 100,000 commits…".into(),
                probe: view_probe,
            })
        })
        .map_err(|e| format!("open window: {e}"))?;
    // Callbacks below run while the window is borrowed, so they update the view through its
    // entity (a `WindowHandle::update` there would fail).
    let entity = handle.root(cx).map_err(|e| format!("window root: {e}"))?;
    let spawn = background_spawner(cx);
    handle
        .update(cx, |_, window, cx| {
            window
                .spawn(cx, async move |cx| {
                    let t = Instant::now();
                    let mut options = CoreOptions::new(spawn);
                    options.app_data_dir = Some(data_dir);
                    let core = match create_core(options).await {
                        Ok(core) => Arc::new(core),
                        Err(e) => {
                            say(&format!("error=create_core {e:?}"));
                            cx.update(|_, cx| cx.quit()).ok();
                            return;
                        }
                    };
                    let core_ms = ms(t.elapsed());
                    let loaded = graph::load(core.client.clone(), repo_dir).await;
                    let (data, times) = match loaded {
                        Ok(v) => v,
                        Err(e) => {
                            say(&format!("error={e}"));
                            cx.update(|_, cx| cx.quit()).ok();
                            return;
                        }
                    };
                    say(&format!("core create_core_ms={core_ms:.1}"));
                    say(&graph::load_line(&times, &data));
                    let data = Arc::new(data);
                    let ready = Instant::now();
                    let _ = cx.update(|window, cx| {
                        say(&memory_line("graph-loaded"));
                        let width = data.width(&geometry);
                        entity.update(cx, |view, cx| {
                            view.data = Some(Arc::clone(&data));
                            view.pan = point((width - WINDOW.0).max(0.0), 0.0);
                            view.status = format!(
                                "{} commits, {} lanes, preset {}",
                                data.total,
                                data.max_lane + 1,
                                args.preset
                            )
                            .into();
                            cx.notify();
                        });
                        let first_args = args.clone();
                        let core_for_quit = Arc::clone(&core);
                        window.on_next_frame(move |window, cx| {
                            say(&format!(
                                "first_frame mode=graph preset={} data_to_first_frame_ms={:.1}",
                                first_args.preset,
                                ms(ready.elapsed())
                            ));
                            let jump_entity = entity.clone();
                            let quit: BeforeQuit = Box::new(move |cx| {
                                cx.spawn(async move |cx| {
                                    core_for_quit.dispose().await;
                                    drop(core_for_quit);
                                    say(&memory_line("graph-core-disposed"));
                                    cx.update(|cx| cx.quit());
                                })
                                .detach();
                            });
                            let bench = Bench {
                                probe: Rc::clone(&probe),
                                frames: first_args.frames,
                                at: point(px(WINDOW.0 / 2.0), px(WINDOW.1 / 2.0)),
                                // Wheel pans toward older history, 40 px per event.
                                delta: point(px(40.0), px(0.0)),
                                jump: Rc::new(move |_, cx, rng| {
                                    jump_entity.update(cx, |view, cx| {
                                        let w = view
                                            .data
                                            .as_ref()
                                            .map_or(0.0, |d| d.width(&view.geometry));
                                        view.jump_to(rng.below(w.max(1.0) as u64) as f32);
                                        cx.notify();
                                    });
                                }),
                                finish: walk_then(
                                    first_args.walk,
                                    entity.clone(),
                                    finish(&first_args, "graph", Some(quit)),
                                ),
                            };
                            run_bench(window, cx, bench);
                        });
                    });
                })
                .detach();
        })
        .map_err(|e| format!("window: {e}"))?;
    Ok(())
}

fn start_diff(args: &Args, cx: &mut App) -> Result<(), String> {
    let kit = args.mode == "kit-diff";
    let t = Instant::now();
    let model = Arc::new(diff::build(args.lines));
    say(&format!(
        "model lines_old={} lines_new={} rows={} changed_pairs={} build_ms={:.1}",
        model.old_lines,
        model.new_lines,
        model.rows(),
        model.changed_pairs,
        ms(t.elapsed())
    ));
    let probe = Rc::new(Probe::default());
    let args = args.clone();
    let rows = model.rows();
    let new_lines = model.new_lines;
    let t_open = Instant::now();
    if kit {
        let files = DiffFile::parse(&model.patch).map_err(|e| format!("parse: {e:?}"))?;
        let parse_ms = ms(t_open.elapsed());
        let view_probe = Rc::clone(&probe);
        let state_slot: Rc<RefCell<Option<gpui::Entity<DiffState>>>> = Rc::default();
        let slot = Rc::clone(&state_slot);
        cx.open_window(
            window_options("Gitaverse kit diff spike", cx),
            move |window, cx| {
                let state = cx.new(|cx| {
                    DiffState::new(files, cx)
                        .with_inline_unit(Some(DiffInlineUnit::Word))
                        .with_context_lines(None)
                });
                *slot.borrow_mut() = Some(state.clone());
                let finish_args = args.clone();
                let bench_probe = Rc::clone(&view_probe);
                window.on_next_frame(move |window, cx| {
                say(&format!(
                    "first_frame mode=kit-diff parse_ms={parse_ms:.1} open_to_first_frame_ms={:.1}",
                    ms(t_open.elapsed())
                ));
                let state_for_jump = state_slot.borrow().clone();
                let bench = Bench {
                    probe: bench_probe,
                    frames: finish_args.frames,
                    at: point(px(WINDOW.0 / 2.0), px(WINDOW.1 / 2.0)),
                    delta: point(px(0.0), px(-100.0)),
                    jump: Rc::new(move |_, cx, rng| {
                        if let Some(state) = &state_for_jump {
                            let line = 1 + rng.below(new_lines as u64) as usize;
                            state.update(cx, |s, cx| {
                                s.scroll_to_line(
                                    DiffLinePosition::new(diff::PATH, DiffSide::Modified, line),
                                    cx,
                                );
                            });
                        }
                    }),
                    finish: finish(&finish_args, "kit-diff", None),
                };
                run_bench(window, cx, bench);
            });
                let view = cx.new(|_| diff::KitDiffView {
                    state,
                    probe: view_probe,
                });
                cx.new(|cx| gpui_component::Root::new(view, window, cx))
            },
        )
        .map_err(|e| format!("open window: {e}"))?;
    } else {
        let scroll = UniformListScrollHandle::new();
        let jump_scroll = scroll.clone();
        let view_probe = Rc::clone(&probe);
        cx.open_window(
            window_options("Gitaverse diff spike", cx),
            move |window, cx| {
                let finish_args = args.clone();
                window.on_next_frame(move |window, cx| {
                    say(&format!(
                        "first_frame mode=diff open_to_first_frame_ms={:.1}",
                        ms(t_open.elapsed())
                    ));
                    let bench = Bench {
                        probe,
                        frames: finish_args.frames,
                        at: point(px(WINDOW.0 / 2.0), px(WINDOW.1 / 2.0)),
                        delta: point(px(0.0), px(-100.0)),
                        jump: Rc::new(move |window, _, rng| {
                            jump_scroll.scroll_to_item(
                                rng.below(rows as u64) as usize,
                                ScrollStrategy::Top,
                            );
                            window.refresh();
                        }),
                        finish: finish(&finish_args, "diff", None),
                    };
                    run_bench(window, cx, bench);
                });
                cx.new(|_| diff::DiffView {
                    model,
                    scroll,
                    probe: view_probe,
                })
            },
        )
        .map_err(|e| format!("open window: {e}"))?;
    }
    Ok(())
}
