//! The screen in a window of its own, for a second monitor: the same live
//! view its pane had, which the workspace took there. A surface's window is
//! its model (`genui/apart.rs`).

use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::{TitleBar, WindowExt as _, v_flex};
use gpui_kit::*;

use super::{Place, ProjectView};
use crate::features::workspace::{self, ClosePane, CloseTab};
use crate::shared::{language, themes, ui};

/// The window's size when the screen has room for it, its smallest, and how
/// far it opens from the main window's corner (px).
const SIZE: (f32, f32) = (960., 760.);
const MIN: (f32, f32) = (360., 320.);
const OFFSET: f32 = 48.;

/// Open `view` in a window near `main`. `opened` runs as it is made, before
/// anything can close it; `closed` once it is gone, however it was closed.
pub fn open(
    view: Entity<ProjectView>,
    main: &Window,
    opened: impl FnOnce(AnyWindowHandle, &mut App) + 'static,
    closed: impl Fn(WindowId, &mut App) + 'static,
    cx: &mut App,
) -> Task<Result<()>> {
    let display = main.display(cx);
    let wanted = size(px(SIZE.0), px(SIZE.1));
    let bounds = display.as_ref().map_or_else(
        || Bounds::centered(None, wanted, cx),
        |display| {
            let screen = display.visible_bounds();
            let size = wanted.min(&screen.size);
            let last = screen.bottom_right() - point(size.width, size.height);
            let beside = main.bounds().origin + point(px(OFFSET), px(OFFSET));
            Bounds::new(beside.min(&last).max(&screen.origin), size)
        },
    );
    let title = view.read(cx).title(cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        display_id: display.map(|display| display.id()),
        window_min_size: Some(size(px(MIN.0), px(MIN.1))),
        window_background: themes::window_background(),
        titlebar: Some(TitlebarOptions {
            title: Some(title.clone()),
            ..TitleBar::title_bar_options()
        }),
        app_id: Some("dev.gentle-shell.gpui".into()),
        #[cfg(target_os = "linux")]
        icon: crate::platform::icons::window_icon(),
        ..TitleBar::window_options()
    };
    let opening = gpui_kit::open_window(options, cx, move |window, cx| {
        window.set_window_title(&title);
        window.focus(&view.read(cx).focus(), cx);
        let handle = window.window_handle();
        let id = handle.window_id();
        let shown = view.clone();
        window.on_window_should_close(cx, move |window, cx| {
            ask_or_close(&shown, window, cx);
            false
        });
        ui::set_side_window(id, true, cx);
        let host = cx.new(|cx| {
            cx.on_release(move |_, cx| {
                ui::set_side_window(id, false, cx);
                closed(id, cx)
            })
            .detach();
            // Back to it with an old reading.
            cx.observe_window_activation(window, |this: &mut ProjectWindow, window, cx| {
                if window.is_window_active() {
                    this.view.update(cx, |view, cx| view.refresh_if_stale(cx));
                }
            })
            .detach();
            ProjectWindow { view }
        });
        opened(handle, cx);
        host
    });
    cx.spawn(async move |_| opening.await.map(|_| ()))
}

/// Close `window` once what runs now is over.
pub fn close(window: AnyWindowHandle, cx: &mut App) {
    cx.defer(move |cx| {
        let _ = window.update(cx, |_, window, _| window.remove_window());
    });
}

/// Close this window, asking first when switches moved would be lost, as a
/// pane does.
fn ask_or_close(view: &Entity<ProjectView>, window: &mut Window, cx: &mut App) {
    let handle = window.window_handle();
    if !view.read(cx).unsaved() {
        return close(handle, cx);
    }
    if window.has_active_dialog(cx) {
        return;
    }
    window.open_alert_dialog(cx, move |alert, _, cx| {
        alert
            .bg(ui::popover_bg())
            .title(language::text(cx, "project.close.title"))
            .description(language::text(cx, "project.close.note"))
            .ok_text(language::text(cx, "project.close.ok"))
            .ok_variant(ButtonVariant::Danger)
            .show_cancel(true)
            .on_ok(move |_, _, cx| {
                close(handle, cx);
                true
            })
    });
}

/// The app's shortcuts and menu entries that act on the workspace: pressed
/// here, they run in the main window, which comes forward.
macro_rules! in_the_main_window {
    ($on:expr; $($action:ident),* $(,)?) => {
        $on$(.on_action(|action: &workspace::$action, _, cx| {
            let action = action.boxed_clone();
            cx.defer(move |cx| {
                if let Some(main) = ui::main_window(cx) {
                    let _ = main.update(cx, |_, window, cx| {
                        window.activate_window();
                        window.dispatch_action(action, cx);
                    });
                }
            });
        }))*
    };
}

struct ProjectWindow {
    view: Entity<ProjectView>,
}

impl Render for ProjectWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // On its way back to a pane, only that one draws it.
        let here = self.view.read(cx).place() == Place::Window;
        let (pane, tab) = (self.view.clone(), self.view.clone());
        let content = v_flex()
            .size_full()
            .bg(ui::screen_bg())
            .on_action(move |_: &ClosePane, window, cx| ask_or_close(&pane, window, cx))
            .on_action(move |_: &CloseTab, window, cx| ask_or_close(&tab, window, cx))
            .child(TitleBar::new().bg(gpui_kit::transparent_black()))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .children(here.then(|| self.view.clone())),
            );
        in_the_main_window!(content;
            NewTab, NewTerminalTab, NewCanvasTab, TilePane, SplitRight, SplitDown,
            ReopenClosed, ToggleFloatingTerminal, ToggleSidebar,
            NextTab, PrevTab, FocusNextPane, FocusPrevPane,
            ActivateTab1, ActivateTab2, ActivateTab3, ActivateTab4, ActivateTab5,
            ActivateTab6, ActivateTab7, ActivateTab8, ActivateTab9,
            NextWorkspace, PrevWorkspace, NextAgent, PrevAgent,
            GoToWorkspace1, GoToWorkspace2, GoToWorkspace3, GoToWorkspace4, GoToWorkspace5,
            GoToWorkspace6, GoToWorkspace7, GoToWorkspace8, GoToWorkspace9,
            FocusComposer, FocusFiles, FocusChanges,
            OpenPalette, OpenExplorer, OpenWorkspaces, OpenSessions, OpenSettings,
        )
    }
}
