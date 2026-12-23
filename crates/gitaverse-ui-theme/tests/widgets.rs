//! The shared widgets on GPUI's headless test platform (`TestAppContext`): layout from the
//! metrics, clicks and keyboard activation, tooltips after their delay, the delayed tooltip
//! helper, the context-menu and toast placement, Kit inputs and GPUI Kit's theme mapping
//! (rust-coding-standards.md §15.6).
//!
//! The test platform has no text system (text has no width) and never activates accessibility
//! (`views.rs`), so these tests check geometry, behaviour and state, not glyphs or names.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gitaverse_ui_model::ThemeKind;
use gitaverse_ui_theme::metrics::{self, control, overlay};
use gitaverse_ui_theme::widgets::{
    Button, ChipButton, ContextMenu, DelayedShow, GRAPH_TIP_DELAY, IconButton, MenuItem, Progress,
    Seg, SegButton, SplitPane, Starfield, TOOLTIP_DELAY, Tab, ToastCard, ToastKindStyle,
    ToastStack, bare_input, field, filter_box, focus_ring_shadows, menu, menu_separator,
    press_watch, scroll_area, tab_list,
};
use gitaverse_ui_theme::{
    Avatar, Icon, IconName, StatusBadge, Theme, palette, path_label, set_theme, theme,
};
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, MouseButton, ParentElement as _, Pixels, Point,
    Render, ScrollDelta, ScrollWheelEvent, Styled as _, TestAppContext, VisualTestContext, Window,
    div, point, prelude::FluentBuilder as _, px, size,
};
use gpui_component::input::InputState;

type Build = Box<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// A window that renders whatever the test builds.
struct Harness {
    build: Build,
}

impl Render for Harness {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        div()
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .items_start()
            .child((self.build)(window, cx))
    }
}

type Log = Rc<RefCell<Vec<String>>>;

fn log() -> Log {
    Rc::new(RefCell::new(Vec::new()))
}

fn record(log: &Log, what: &str) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
    let log = Rc::clone(log);
    let what = what.to_owned();
    move |_, _, _| log.borrow_mut().push(what.clone())
}

/// Opens a 1280 × 800 window rendering `build`, with Kit and the dark theme installed.
fn open(
    cx: &mut TestAppContext,
    build: impl Fn(&mut Window, &mut App) -> AnyElement + 'static,
) -> &mut VisualTestContext {
    cx.update(|cx| {
        gpui_component::init(cx);
        set_theme(cx, ThemeKind::Dark);
    });
    let (_, window) = cx.add_window_view(|_, _| Harness {
        build: Box::new(build),
    });
    window.simulate_resize(size(px(1280.0), px(800.0)));
    window.run_until_parked();
    window
}

fn bounds(window: &mut VisualTestContext, selector: &'static str) -> gpui::Bounds<Pixels> {
    window
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("no element {selector}"))
}

/// Presses and releases `key` (GPUI synthesizes a click on the focused element on release).
fn press(window: &mut VisualTestContext, key: &str) {
    let keystroke = Keystroke::parse(key).unwrap();
    window.simulate_event(KeyDownEvent {
        keystroke: keystroke.clone(),
        is_held: false,
        prefer_character_input: false,
    });
    window.simulate_event(KeyUpEvent { keystroke });
}

/// Moves focus to the next tab stop and repaints, so the focused element listens for keys.
fn tab(window: &mut VisualTestContext) {
    window.update(|window, cx| {
        window.focus_next(cx);
        window.draw(cx).clear(cx);
    });
    window.run_until_parked();
}

fn click(window: &mut VisualTestContext, selector: &'static str) {
    let center = bounds(window, selector).center();
    window.simulate_click(center, Modifiers::none());
    window.run_until_parked();
}

#[gpui::test]
fn buttons_take_their_size_from_the_stylesheet(cx: &mut TestAppContext) {
    let window = open(cx, |_, _| {
        div()
            .flex()
            .flex_col()
            .items_start()
            .child(Button::new("default", "Fetch"))
            .child(Button::new("small", "Fetch").small())
            .child(Button::new("medium", "Fetch").medium().primary())
            .child(IconButton::new("close", IconName::Close, "Close tab"))
            .child(
                Seg::new("size-by", "Star size").child(SegButton::new("lines", "Lines").on(true)),
            )
            .child(ChipButton::new("focus-head", "Focus HEAD").icon(IconName::FilterCenterFocus))
            .into_any_element()
    });
    assert_eq!(
        bounds(window, "button-default").size.height,
        control::BUTTON_HEIGHT
    );
    assert_eq!(
        bounds(window, "button-small").size.height,
        control::BUTTON_SM_HEIGHT
    );
    assert_eq!(
        bounds(window, "button-medium").size.height,
        control::BUTTON_MD_HEIGHT
    );
    // `.icon-btn`: a 15 px glyph with 2 px padding.
    let icon = bounds(window, "icon-button-close");
    let edge = metrics::icon::BUTTON + control::ICON_BUTTON_PADDING * 2.0;
    assert_eq!(icon.size, size(edge, edge));
    assert_eq!(
        bounds(window, "seg-lines").size.height,
        control::SEG_BUTTON_HEIGHT
    );
    assert_eq!(
        bounds(window, "chip-focus-head").size.height,
        control::SEARCH_HEIGHT
    );
}

#[gpui::test]
fn buttons_run_their_handler_on_click_and_not_when_disabled(cx: &mut TestAppContext) {
    let clicks = log();
    let l = Rc::clone(&clicks);
    let window = open(cx, move |_, _| {
        div()
            .flex()
            .flex_col()
            .items_start()
            .child(Button::new("save", "Save").on_click(record(&l, "save")))
            .child(
                Button::new("off", "Push")
                    .disabled(true)
                    .on_click(record(&l, "off")),
            )
            .child(IconButton::new("x", IconName::Close, "Close").on_click(record(&l, "x")))
            .child(
                SegButton::new("split", "Split")
                    .on(false)
                    .on_click(record(&l, "split")),
            )
            .child(ChipButton::new("ws", "Whitespace").on_click(record(&l, "ws")))
            .child(
                ChipButton::new("still", "Motion")
                    .disabled(true)
                    .on_click(record(&l, "still")),
            )
            .child(
                tab_list("tabs", "Repositories").child(
                    Tab::new("repo", "gitaverse")
                        .active(true)
                        .on_click(record(&l, "tab")),
                ),
            )
            .into_any_element()
    });
    for selector in [
        "button-save",
        "button-off",
        "icon-button-x",
        "seg-split",
        "chip-ws",
        "chip-still",
        "tab-repo",
    ] {
        click(window, selector);
    }
    assert_eq!(*clicks.borrow(), ["save", "x", "split", "ws", "tab"]);
}

#[gpui::test]
fn buttons_are_tab_stops_that_enter_and_space_activate(cx: &mut TestAppContext) {
    let clicks = log();
    let l = Rc::clone(&clicks);
    let window = open(cx, move |_, _| {
        div()
            .child(Button::new("first", "First").on_click(record(&l, "first")))
            .child(Button::new("skipped", "Skipped").disabled(true))
            .child(IconButton::new("second", IconName::Undo, "Undo").on_click(record(&l, "second")))
            .into_any_element()
    });
    tab(window);
    press(window, "enter");
    tab(window);
    press(window, "space");
    assert_eq!(*clicks.borrow(), ["first", "second"]);
}

#[gpui::test]
fn link_buttons_line_up_with_text_and_activate_like_buttons(cx: &mut TestAppContext) {
    let clicks = log();
    let l = Rc::clone(&clicks);
    let window = open(cx, move |_, _| {
        div()
            .flex()
            .flex_col()
            .items_start()
            .child(Button::new("plain", "Show me").small())
            .child(
                Button::new("link", "Show me")
                    .link()
                    .small()
                    .on_click(record(&l, "link")),
            )
            .into_any_element()
    });
    let plain = bounds(window, "button-plain");
    let link = bounds(window, "button-link");
    assert_eq!(link.size.height, control::BUTTON_SM_HEIGHT);
    // The same label, with a smaller side padding and no 1 px border; a negative margin pulls
    // the link's text back to the left edge the plain button starts at.
    assert_eq!(
        plain.size.width - link.size.width,
        (control::BUTTON_SM_PADDING - control::LINK_PADDING) * 2.0 + px(2.0)
    );
    assert_eq!(link.left(), plain.left() - control::LINK_PADDING);
    // The first tab stop is the plain button.
    tab(window);
    tab(window);
    press(window, "enter");
    click(window, "button-link");
    assert_eq!(*clicks.borrow(), ["link", "link"]);
}

#[gpui::test]
fn a_button_can_use_the_focus_handle_it_is_given(cx: &mut TestAppContext) {
    let clicks = log();
    let l = Rc::clone(&clicks);
    let handle = cx.update(|cx| cx.focus_handle().tab_index(0).tab_stop(true));
    let h = handle.clone();
    let window = open(cx, move |_, _| {
        div()
            .child(Button::new("first", "First").on_click(record(&l, "first")))
            .child(
                Button::new("tracked", "Tracked")
                    .track_focus(&h)
                    .on_click(record(&l, "tracked")),
            )
            .into_any_element()
    });
    tab(window);
    assert!(!window.update(|window, _| handle.is_focused(window)));
    tab(window);
    assert!(window.update(|window, _| handle.is_focused(window)));
    press(window, "space");
    assert_eq!(*clicks.borrow(), ["tracked"]);
    // Focusing the handle from outside focuses the button.
    tab(window);
    window.update(|window, cx| {
        window.focus(&handle, cx);
        window.draw(cx).clear(cx);
    });
    window.run_until_parked();
    press(window, "enter");
    assert_eq!(*clicks.borrow(), ["tracked", "tracked"]);
}

#[gpui::test]
fn tooltips_show_after_the_delay(cx: &mut TestAppContext) {
    let window = open(cx, |_, _| {
        div()
            .p(px(40.0))
            .child(IconButton::new("new-tab", IconName::Add, "New tab").title("New tab (Ctrl+T)"))
            .into_any_element()
    });
    let center = bounds(window, "icon-button-new-tab").center();
    window.simulate_mouse_move(center, None, Modifiers::none());
    window.run_until_parked();
    assert_eq!(window.debug_bounds("tooltip"), None);
    window.executor().advance_clock(TOOLTIP_DELAY);
    window.run_until_parked();
    let tip = bounds(window, "tooltip");
    assert!(tip.size.height > px(0.0));
    // Moving away hides it.
    window.simulate_mouse_move(point(px(900.0), px(700.0)), None, Modifiers::none());
    window.executor().advance_clock(Duration::from_secs(1));
    window.run_until_parked();
    assert_eq!(window.debug_bounds("tooltip"), None);
}

/// Two buttons with tooltips in a window that watches its presses, and their middles.
fn watched(cx: &mut TestAppContext) -> (&mut VisualTestContext, Point<Pixels>, Point<Pixels>) {
    let window = open(cx, |_, _| {
        div()
            .flex()
            .gap(px(200.0))
            .p(px(40.0))
            .child(press_watch())
            .child(IconButton::new("one", IconName::Add, "One").title("One"))
            .child(IconButton::new("two", IconName::Add, "Two").title("Two"))
            .into_any_element()
    });
    let one = bounds(window, "icon-button-one").center();
    let two = bounds(window, "icon-button-two").center();
    (window, one, two)
}

/// Rests the pointer at `at` for `time`; whether a tooltip shows then.
fn rest(window: &mut VisualTestContext, at: Point<Pixels>, time: Duration) -> bool {
    window.simulate_mouse_move(at, None, Modifiers::none());
    window.run_until_parked();
    window.executor().advance_clock(time);
    window.run_until_parked();
    window.debug_bounds("tooltip").is_some()
}

#[gpui::test]
fn a_press_keeps_the_hint_of_what_it_pressed_away(cx: &mut TestAppContext) {
    let (window, one, two) = watched(cx);
    let away = point(px(900.0), px(700.0));
    let near = one + point(px(3.0), px(0.0));
    // Pressed while the hint waits for its delay: it does not come up over what the click
    // opened, nor with a small move there.
    assert!(!rest(window, one, TOOLTIP_DELAY / 2));
    window.simulate_click(one, Modifiers::none());
    assert!(!rest(window, one, TOOLTIP_DELAY));
    assert!(!rest(window, near, TOOLTIP_DELAY));
    // It comes back with the pointer, and the next control has its own at once.
    rest(window, away, TOOLTIP_DELAY);
    assert!(rest(window, one, TOOLTIP_DELAY));
    window.simulate_click(one, Modifiers::none());
    assert!(!rest(window, near, TOOLTIP_DELAY));
    assert!(rest(window, two, TOOLTIP_DELAY));
}

#[gpui::test]
fn a_drop_keeps_the_hint_of_its_target_away(cx: &mut TestAppContext) {
    let (window, one, two) = watched(cx);
    window.simulate_mouse_down(one, MouseButton::Left, Modifiers::none());
    window.simulate_mouse_move(two, MouseButton::Left, Modifiers::none());
    window.executor().advance_clock(TOOLTIP_DELAY / 2);
    window.simulate_mouse_up(two, MouseButton::Left, Modifiers::none());
    assert!(!rest(window, two, TOOLTIP_DELAY));
    rest(window, one, TOOLTIP_DELAY);
    assert!(rest(window, two, TOOLTIP_DELAY));
}

/// A view with a delayed tooltip, like the graph's commit card.
#[derive(Default)]
struct Hovering {
    tip: DelayedShow<String>,
}

impl Render for Hovering {
    fn render(&mut self, _: &mut Window, _: &mut Context<'_, Self>) -> impl IntoElement {
        div().children(self.tip.shown().cloned())
    }
}

fn tip_of(view: &mut Hovering) -> &mut DelayedShow<String> {
    &mut view.tip
}

#[gpui::test]
fn delayed_show_waits_replaces_and_cancels(cx: &mut TestAppContext) {
    let (view, window) = cx.add_window_view(|_, _| Hovering::default());
    let shown = |window: &mut VisualTestContext, view: &Entity<Hovering>| {
        view.read_with(window, |v, _| v.tip.shown().cloned())
    };

    view.update(window, |v, cx| {
        v.tip.schedule("c1".to_owned(), GRAPH_TIP_DELAY, tip_of, cx);
    });
    window.executor().advance_clock(Duration::from_millis(219));
    window.run_until_parked();
    assert_eq!(shown(window, &view), None);
    assert!(view.read_with(window, |v, _| v.tip.is_pending()));
    window.executor().advance_clock(Duration::from_millis(1));
    window.run_until_parked();
    assert_eq!(shown(window, &view).as_deref(), Some("c1"));

    // Sweeping to another star: the first stays until the second's delay ends.
    view.update(window, |v, cx| {
        v.tip.schedule("c2".to_owned(), GRAPH_TIP_DELAY, tip_of, cx);
    });
    window.executor().advance_clock(Duration::from_millis(100));
    window.run_until_parked();
    assert_eq!(shown(window, &view).as_deref(), Some("c1"));
    view.update(window, |v, cx| {
        v.tip.schedule("c3".to_owned(), GRAPH_TIP_DELAY, tip_of, cx);
    });
    window.executor().advance_clock(GRAPH_TIP_DELAY);
    window.run_until_parked();
    assert_eq!(shown(window, &view).as_deref(), Some("c3"));

    // Leaving hides at once and cancels what was pending.
    view.update(window, |v, cx| {
        v.tip.schedule("c4".to_owned(), GRAPH_TIP_DELAY, tip_of, cx);
        assert!(v.tip.hide());
        assert!(!v.tip.hide());
    });
    window.executor().advance_clock(GRAPH_TIP_DELAY * 2);
    window.run_until_parked();
    assert_eq!(shown(window, &view), None);
}

#[gpui::test]
fn the_split_pane_without_sides_is_all_main(cx: &mut TestAppContext) {
    let window = open(cx, |_, _| {
        SplitPane::new("workspace", div().size_full()).into_any_element()
    });
    assert_eq!(bounds(window, "split-main").size.width, px(1280.0));
    assert_eq!(window.debug_bounds("split-start"), None);
    assert_eq!(window.debug_bounds("split-end"), None);
}

#[gpui::test]
fn the_context_menu_opens_at_the_pointer_inside_the_window(cx: &mut TestAppContext) {
    let picked = log();
    let l = Rc::clone(&picked);
    let pointer = Rc::new(RefCell::new(point(px(100.0), px(120.0))));
    let at = Rc::clone(&pointer);
    let window = open(cx, move |_, cx| {
        let t = *theme(cx);
        ContextMenu::new("ctx", "a1b2c3d · Fix lanes", *at.borrow())
            .title("a1b2c3d · Fix lanes")
            .child(
                MenuItem::new("checkout", "Checkout")
                    .hint("⏎")
                    .on_click(record(&l, "checkout")),
            )
            .child(menu_separator("sep-1", &t))
            .child(
                MenuItem::new("reset", "Reset main to here")
                    .danger(true)
                    .on_click(record(&l, "reset")),
            )
            .into_any_element()
    });
    let menu = bounds(window, "context-menu");
    assert_eq!(menu.origin, point(px(100.0), px(120.0)));
    assert_eq!(menu.size.width, overlay::CONTEXT_MENU_WIDTH);
    click(window, "menu-item-reset");
    assert_eq!(*picked.borrow(), ["reset"]);

    // Near the bottom-right corner it moves back inside (TS innerWidth - 260, innerHeight - 420).
    *pointer.borrow_mut() = point(px(1250.0), px(790.0));
    window.update(|window, _| window.refresh());
    window.run_until_parked();
    assert_eq!(
        bounds(window, "context-menu").origin,
        point(px(1280.0 - 260.0), px(800.0 - 420.0))
    );
}

#[gpui::test]
fn a_disabled_menu_item_is_inert_and_not_a_tab_stop(cx: &mut TestAppContext) {
    let picked = log();
    let l = Rc::clone(&picked);
    let window = open(cx, move |_, cx| {
        let t = *theme(cx);
        menu("m", "Since", &t)
            .w(px(300.0))
            .child(
                MenuItem::new("first", "Last commit")
                    .hint("uncommitted changes only")
                    .on_click(record(&l, "first")),
            )
            .child(
                MenuItem::new("off", "90 days ago")
                    .hint("not available")
                    .disabled(true)
                    .on_click(record(&l, "off")),
            )
            .child(MenuItem::new("last", "Nothing").on_click(record(&l, "last")))
            .into_any_element()
    });
    // It is drawn as a whole entry, as high as the others.
    assert_eq!(
        bounds(window, "menu-item-off").size.height,
        bounds(window, "menu-item-first").size.height
    );
    // A click does nothing.
    click(window, "menu-item-off");
    assert!(picked.borrow().is_empty());
    // Tab goes from the first entry to the last: the disabled one is not a stop.
    tab(window);
    press(window, "enter");
    tab(window);
    press(window, "enter");
    assert_eq!(*picked.borrow(), ["first", "last"]);
}

#[gpui::test]
fn a_menu_item_that_is_off_is_inert_but_can_be_reached_for_its_reason(cx: &mut TestAppContext) {
    let picked = log();
    let l = Rc::clone(&picked);
    let window = open(cx, move |_, cx| {
        let t = *theme(cx);
        menu("m", "Worktree", &t)
            .w(px(300.0))
            .child(
                MenuItem::new("open", "Open")
                    .off_because(Some("This tab shows it"))
                    .on_click(record(&l, "open")),
            )
            .child(
                MenuItem::new("copy", "Copy path")
                    .off_because(None::<&str>)
                    .on_click(record(&l, "copy")),
            )
            .into_any_element()
    });
    // Neither a click, which also focuses it, nor Enter runs it.
    click(window, "menu-item-open");
    press(window, "enter");
    assert!(picked.borrow().is_empty());
    tab(window);
    press(window, "enter");
    assert_eq!(*picked.borrow(), ["copy"]);
    let at = bounds(window, "menu-item-open").center();
    window.simulate_mouse_move(at, None, Modifiers::none());
    window.executor().advance_clock(TOOLTIP_DELAY);
    window.run_until_parked();
    assert!(window.debug_bounds("tooltip").is_some());
}

#[gpui::test]
fn toasts_stack_in_the_bottom_right_corner_and_wire_their_buttons(cx: &mut TestAppContext) {
    let calls = log();
    let l = Rc::clone(&calls);
    let window = open(cx, move |_, _| {
        ToastStack::new()
            .child(
                ToastCard::new("t1", "Merged fix/lanes into main")
                    .icon(IconName::from_name("call_merge"))
                    .on_undo(record(&l, "undo"))
                    .on_dismiss(record(&l, "dismiss t1")),
            )
            .child(
                ToastCard::new("t2", "Push rejected")
                    .kind(ToastKindStyle::Error)
                    .fix("Pull first, then push again.")
                    .action("Pull", record(&l, "pull"))
                    .on_dismiss(record(&l, "dismiss t2")),
            )
            .into_any_element()
    });
    let stack = bounds(window, "toasts");
    assert_eq!(stack.right(), px(1280.0) - overlay::TOASTS_RIGHT);
    assert_eq!(stack.bottom(), px(800.0) - overlay::TOASTS_BOTTOM);
    assert_eq!(stack.size.width, px(400.0));
    // Newest last: the error toast is below the first one.
    assert!(bounds(window, "toast-t1").bottom() <= bounds(window, "toast-t2").top());

    click(window, "toast-undo-t1");
    click(window, "icon-button-toast-dismiss-t1");
    click(window, "button-toast-action-t2-Pull");
    click(window, "icon-button-toast-dismiss-t2");
    assert_eq!(
        *calls.borrow(),
        ["undo", "dismiss t1", "pull", "dismiss t2"]
    );
}

#[gpui::test]
fn progress_bars_fill_their_share_and_animate_when_unknown(cx: &mut TestAppContext) {
    let window = open(cx, |_, _| {
        div()
            .child(
                div()
                    .debug_selector(|| "half".to_owned())
                    .child(Progress::new("op", Some(50.0), px(120.0))),
            )
            .child(Progress::new("fetch", None, px(120.0)))
            .into_any_element()
    });
    let track = bounds(window, "half");
    assert_eq!(track.size.width, px(120.0));
    assert_eq!(track.size.height, px(4.0));
    // The indeterminate bar keeps animating without errors.
    window.executor().advance_clock(Duration::from_millis(600));
    window.run_until_parked();
}

#[gpui::test]
fn icons_badges_and_avatars_have_the_prototype_sizes(cx: &mut TestAppContext) {
    let window = open(cx, |_, cx| {
        let t = *theme(cx);
        div()
            .flex()
            .flex_col()
            .items_start()
            .child(
                div()
                    .debug_selector(|| "icon".to_owned())
                    .child(Icon::new(IconName::Search)),
            )
            .child(
                div().debug_selector(|| "big-icon".to_owned()).child(
                    Icon::new(IconName::Warning)
                        .size(px(20.0))
                        .fill(true)
                        .color(t.warn),
                ),
            )
            .child(
                div()
                    .debug_selector(|| "badge".to_owned())
                    .child(StatusBadge::new("src/a.rs", "M")),
            )
            .child(
                div()
                    .debug_selector(|| "avatar".to_owned())
                    .child(Avatar::new("AR", palette::AUTHOR_COLORS[0]).title("Ana Ruiz")),
            )
            .child(div().child(path_label("src/model/diff.ts", &t)))
            .into_any_element()
    });
    assert_eq!(bounds(window, "icon").size, size(px(16.0), px(16.0)));
    assert_eq!(bounds(window, "big-icon").size, size(px(20.0), px(20.0)));
    assert_eq!(bounds(window, "badge").size.width, control::BADGE_WIDTH);
    assert_eq!(
        bounds(window, "avatar").size,
        size(control::AVATAR, control::AVATAR)
    );
}

#[gpui::test]
fn kit_inputs_take_typed_text(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let state: Rc<RefCell<Option<Entity<InputState>>>> = Rc::new(RefCell::new(None));
    let slot = Rc::clone(&state);
    let window = open(cx, move |window, cx| {
        let input = slot
            .borrow_mut()
            .get_or_insert_with(|| {
                cx.new(|cx| InputState::new(window, cx).placeholder("Branch name"))
            })
            .clone();
        let t = *theme(cx);
        div()
            .w(px(300.0))
            .child(div().debug_selector(|| "field".to_owned()).child(field(
                &input,
                "Branch name",
                &t,
            )))
            .child(
                filter_box(IconName::FilterList, &t)
                    .child(bare_input(&input, "Filter", &t, window, cx)),
            )
            .into_any_element()
    });
    assert_eq!(bounds(window, "field").size.height, control::FIELD_HEIGHT);
    let input = state.borrow().clone().unwrap();
    window.update(|window, cx| input.update(cx, |s, cx| s.focus(window, cx)));
    window.run_until_parked();
    window.simulate_input("fix/lanes");
    window.run_until_parked();
    assert_eq!(input.read_with(window, |s, _| s.value()), "fix/lanes");
}

/// app.css `input:focus-visible { outline: 2px solid var(--focus) }`: a bare input (filter,
/// search, palette) shows the focus ring while it has focus, and only then.
#[gpui::test]
fn bare_inputs_show_the_focus_ring_while_focused(cx: &mut TestAppContext) {
    cx.update(gpui_component::init);
    let state: Rc<RefCell<Option<Entity<InputState>>>> = Rc::new(RefCell::new(None));
    let ring: Rc<RefCell<Vec<usize>>> = Rc::new(RefCell::new(Vec::new()));
    let (slot, seen) = (Rc::clone(&state), Rc::clone(&ring));
    let window = open(cx, move |window, cx| {
        let input = slot
            .borrow_mut()
            .get_or_insert_with(|| cx.new(|cx| InputState::new(window, cx)))
            .clone();
        let t = *theme(cx);
        let mut bare = bare_input(&input, "Filter", &t, window, cx);
        let shadows = gpui::Styled::style(&mut bare)
            .box_shadow
            .as_ref()
            .map_or(0, Vec::len);
        seen.borrow_mut().push(shadows);
        div()
            .w(px(300.0))
            .child(filter_box(IconName::FilterList, &t).child(bare))
            .into_any_element()
    });
    assert_eq!(ring.borrow().last().copied(), Some(0), "no ring unfocused");
    let input = state.borrow().clone().unwrap();
    window.update(|window, cx| input.update(cx, |s, cx| s.focus(window, cx)));
    window.run_until_parked();
    assert_eq!(
        ring.borrow().last().copied(),
        Some(focus_ring_shadows(&Theme::DARK).len()),
        "the ring while focused"
    );
    window.update(Window::blur);
    window.run_until_parked();
    assert_eq!(ring.borrow().last().copied(), Some(0), "gone after blur");
}

#[gpui::test]
fn scroll_areas_scroll_their_content(cx: &mut TestAppContext) {
    let window = open(cx, |_, _| {
        div()
            .h(px(200.0))
            .w(px(300.0))
            .flex()
            .flex_col()
            .child(scroll_area("list").flex_1().children((0..100).map(|i| {
                div()
                    .when(i == 0, |d| d.debug_selector(|| "row-0".to_owned()))
                    .h(px(20.0))
                    .flex_none()
                    .into_any_element()
            })))
            .into_any_element()
    });
    let before = bounds(window, "row-0").top();
    window.simulate_event(ScrollWheelEvent {
        position: point(px(100.0), px(100.0)),
        delta: ScrollDelta::Pixels(point(px(0.0), px(-60.0))),
        ..ScrollWheelEvent::default()
    });
    window.run_until_parked();
    assert_eq!(bounds(window, "row-0").top(), before - px(60.0));
}

#[gpui::test]
fn the_starfield_paints_in_every_theme(cx: &mut TestAppContext) {
    let window = open(cx, |_, _| {
        div()
            .debug_selector(|| "sky".to_owned())
            .relative()
            .size_full()
            .child(Starfield::new())
            .into_any_element()
    });
    for kind in [ThemeKind::Light, ThemeKind::HighContrast, ThemeKind::Dark] {
        window.update(|_, cx| set_theme(cx, kind));
        window.run_until_parked();
        assert_eq!(bounds(window, "sky").size, size(px(1280.0), px(800.0)));
    }
}

#[gpui::test]
fn set_theme_maps_the_tokens_onto_gpui_kit(cx: &mut TestAppContext) {
    cx.update(|cx| {
        gpui_component::init(cx);
        for kind in [ThemeKind::Light, ThemeKind::HighContrast, ThemeKind::Dark] {
            set_theme(cx, kind);
            let t = Theme::for_kind(kind);
            let kit = gpui_component::Theme::global(cx);
            assert_eq!(kit.is_dark(), kind != ThemeKind::Light, "{kind:?}");
            assert_eq!(kit.background, t.bg.into());
            assert_eq!(kit.foreground, t.text.into());
            assert_eq!(kit.primary, t.accent.into());
            assert_eq!(kit.primary_foreground, t.ink.into());
            assert_eq!(kit.ring, t.focus.into());
            assert_eq!(kit.popover, t.raised.into());
            assert_eq!(kit.list_active, t.accent_soft.into());
            assert_eq!(kit.scrollbar_thumb, t.line2.into());
            assert_eq!(kit.danger, t.del.into());
            assert_eq!(kit.font_family.as_ref(), "Geist");
            assert_eq!(kit.mono_font_family.as_ref(), "Geist Mono");
            assert_eq!(kit.radius, metrics::radius::CONTROL);
        }
    });
}

#[gpui::test]
fn set_theme_before_kit_is_installed_sets_only_the_tokens(cx: &mut TestAppContext) {
    cx.update(|cx| {
        set_theme(cx, ThemeKind::Light);
        assert_eq!(*theme(cx), Theme::LIGHT);
        assert!(!cx.has_global::<gpui_component::Theme>());
    });
}
