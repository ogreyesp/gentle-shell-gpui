//! What the title bar's meter asks the window (`features/resource_meter`):
//! which conversations and terminals run on this computer and in which
//! process, and going to one of them.

use gentle_core::remote_machines::THIS_MACHINE;
use gentle_core::resource_meter::Known;
use pi_rpc::remote::relay::SessionInfo;

use super::*;
use crate::features::remote::{self, MachineState};
use crate::features::resource_meter::{Place, PlaceKey, Places};
use crate::features::terminal::TerminalView;

/// The sessions of this computer's server, while it is there to say them.
fn served(cx: &App) -> &[SessionInfo] {
    remote::this_computer(cx)
        .filter(|machine| machine.state == MachineState::Connected)
        .map_or(&[], |machine| &machine.sessions)
}

/// How the processes of a terminal of this computer are told, while its shell
/// runs.
fn terminal_known(terminal: &TerminalView) -> Option<Known> {
    Some(Known {
        pid: Some(terminal.shell_pid()?),
        mark: Some(terminal.mark().to_owned()),
    })
}

impl Workspace {
    /// Every conversation and terminal of this computer, never those of
    /// another machine. An agent asleep has no process, but something it
    /// left running may be there.
    pub(crate) fn measured_places(&self, cx: &App) -> Places {
        let served = served(cx);
        let (sessions, spaces) = self.all_sessions(cx);
        let mut known: Vec<Place> = sessions
            .into_iter()
            .filter(|session| session.machine.is_none())
            .filter_map(|session| {
                let known = self.session_known(&session.key, served, cx)?;
                let working = match session.running_subagents {
                    0 => None,
                    1 => Some(language::text(cx, "meter.helpers.one")),
                    n => {
                        let many = language::text(cx, "meter.helpers.many");
                        Some(many.replace("{}", &n.to_string()))
                    }
                };
                Some(Place {
                    key: PlaceKey::Session(session.key),
                    known,
                    title: session.title,
                    about: [Some(session.workspace.name), working]
                        .into_iter()
                        .flatten()
                        .collect(),
                })
            })
            .collect();
        let mut panes: Vec<_> = self.panes.iter().collect();
        panes.sort_by_key(|(id, _)| **id);
        known.extend(panes.into_iter().filter_map(|(id, pane)| {
            let terminal = pane.item.view.clone().downcast::<TerminalView>().ok()?;
            let (space, _) = self.pane_location(*id)?;
            Some(Place {
                key: PlaceKey::Terminal(*id),
                known: terminal_known(terminal.read(cx))?,
                title: language::text(cx, "meter.terminal"),
                about: vec![spaces[space].name.clone(), pane.title.to_string()],
            })
        }));
        known.extend(self.floating_terminal.as_ref().and_then(|float| {
            let terminal = float.view.read(cx);
            Some(Place {
                key: PlaceKey::FloatingTerminal,
                known: terminal_known(terminal)?,
                title: language::text(cx, "meter.floating_terminal"),
                about: vec![terminal.title().to_string()],
            })
        }));
        let mut awake = served
            .iter()
            .filter(|info| !info.hibernated && info.error.is_none())
            .peekable();
        Places {
            known,
            unnamed: awake.peek().is_some() && awake.all(|info| info.pid.is_none()),
        }
    }

    /// How the processes of session `key` are told: its agent, its tab's own
    /// or the one this computer's server says, and its conversation's file.
    fn session_known(&self, key: &SessionKey, served: &[SessionInfo], cx: &App) -> Option<Known> {
        let listed = |id: &str| served.iter().find(|info| info.id == id);
        let (pid, info, file) = match key {
            SessionKey::Pane(id) => {
                let agent = self.pane_agent(*id, cx)?;
                let agent = agent.read(cx);
                let followed = agent.remote_session().map(|at| at.session.as_str());
                (
                    agent.resources().backend.map(|(pid, ..)| pid),
                    agent.served().or(followed).and_then(listed),
                    agent.session_file(),
                )
            }
            SessionKey::Saved { tab, leaf } => {
                let mut tabs = self.spaces.iter().flat_map(|space| &space.tabs);
                let TabState::Unbuilt(saved) = &tabs.find(|found| found.id == *tab)?.state else {
                    return None;
                };
                let leaves = saved.layout.leaves();
                let pane = leaves.get(*leaf)?;
                let info = pane.served.as_deref().and_then(listed);
                (None, info, pane.session.clone())
            }
            SessionKey::Detached { machine, session } => {
                let here = machine == THIS_MACHINE;
                (None, here.then(|| listed(session)).flatten(), None)
            }
        };
        // The server's words first: they are the agent's own, which it gives
        // to what it runs.
        let said = info.and_then(|info| info.session_file.clone());
        let known = Known {
            pid: pid.or_else(|| info?.pid),
            mark: said.or_else(|| file?.into_os_string().into_string().ok()),
        };
        (known != Known::default()).then_some(known)
    }

    /// Show what `key` names, over which nothing stays: it may be asked from
    /// the meter's own window. Nothing happens when it is gone.
    pub(crate) fn show_measured(
        &mut self,
        key: &PlaceKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match key {
            PlaceKey::Session(SessionKey::Pane(pane)) | PlaceKey::Terminal(pane) => {
                self.uncover_pane(*pane, window, cx);
            }
            PlaceKey::Session(key) => {
                self.dismiss_floating_terminal(cx);
                self.open_by_key(key, window, cx);
            }
            PlaceKey::FloatingTerminal => {
                if self.floating_terminal.is_some() && !self.floating_terminal_visible() {
                    self.on_toggle_floating_terminal(&ToggleFloatingTerminal, window, cx);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::path::PathBuf;
    use std::rc::Rc;
    use std::time::Duration;

    use gentle_core::resource_meter::{Fit, Said};
    use gpui_kit::{
        AnyWindowHandle, Bounds, Entity, Modifiers, Pixels, TestAppContext, VisualTestContext,
        WindowVisibility, point, px, size,
    };

    use super::super::render::tests::{drawn_workspace, long_named_space};
    use super::super::{PaletteAction, TabLayout, Workspace};
    use crate::features::resource_meter::tests::{
        APP, GB, MB, SERVER, Told, app_alone, drawn, is_open, measuring, on, on_this_system,
        process, rows, says, watch,
    };
    use crate::features::resource_meter::{self, setting};
    use crate::shared::{language, themes};

    /// Every frame there is to draw: one lays the bar out, the next draws
    /// for it.
    fn draw(cx: &mut VisualTestContext) {
        for _ in 0..3 {
            cx.run_until_parked();
            cx.update(|window, cx| {
                let _ = window.draw(cx);
            });
        }
        cx.run_until_parked();
    }

    fn wait(seconds: u64, cx: &mut VisualTestContext) {
        for _ in 0..seconds {
            cx.executor().advance_clock(Duration::from_secs(1));
            draw(cx);
        }
    }

    fn press(selector: &'static str, cx: &mut VisualTestContext) {
        let at = cx.debug_bounds(selector).expect(selector).center();
        cx.simulate_click(at, Modifiers::none());
        draw(cx);
    }

    fn turn(setting: gentle_core::resource_meter::Setting, cx: &mut VisualTestContext) {
        cx.update(|_, cx| resource_meter::set(setting, cx));
        draw(cx);
    }

    /// A workspace with more tabs than fit, drawn `width` px wide with the
    /// meter off.
    fn window(
        told: &Told,
        store: Option<PathBuf>,
        width: f32,
        scale: f32,
        cx: &mut TestAppContext,
    ) -> (Entity<Workspace>, VisualTestContext) {
        cx.update(|cx| watch(store, told, cx));
        let (workspace, mut cx) = drawn_workspace(cx, long_named_space(6), width, scale);
        cx.update(|window, cx| {
            cx.set_reduce_motion(true);
            language::use_for_test("es", cx);
            // The window takes its size from the interface's in each frame.
            themes::set_interface_size((scale * 100.) as u16, cx);
            window.activate_window();
        });
        draw(&mut cx);
        (workspace, cx)
    }

    /// The app has one main window: this one goes before the next.
    fn close(cx: &mut VisualTestContext) {
        cx.update(|window, _| window.remove_window());
        cx.run_until_parked();
    }

    /// The bounds of what the title bar must never lose, and whether each is
    /// whole in the window.
    fn essentials(cx: &mut VisualTestContext) -> Vec<(Bounds<Pixels>, bool)> {
        let width = cx.update(|window, _| window.viewport_size().width);
        ["title-floating-terminal", "title-bar-actions"]
            .map(|selector| {
                let bounds = cx.debug_bounds(selector).expect(selector);
                let whole = bounds.left() >= px(0.) && bounds.right() <= width;
                (bounds, whole)
            })
            .into()
    }

    /// How wide the tab strip is, and how much of each fixed part of the title
    /// bar's left is in sight: what goes past the buttons' room is cut.
    fn left(
        workspace: &Entity<Workspace>,
        scale: f32,
        cx: &mut VisualTestContext,
    ) -> (Pixels, Vec<Option<Pixels>>) {
        let strip = workspace.read_with(cx, |ws, _| ws.tab_list.strip.bounds().size.width);
        let cut = cx.debug_bounds("title-bar-actions").unwrap().left() - px(12. * scale);
        let parts = [
            "command-center-entry",
            "workspace-chip",
            "title-new-workspace",
        ]
        .map(|selector| {
            let part = cx.debug_bounds(selector)?;
            Some((part.right().min(cut) - part.left()).max(px(0.)))
        });
        (strip, parts.into())
    }

    /// S7: the meter gives way before anything at the title bar's left: the
    /// tab strip keeps room for its widest tab, or all it has without the
    /// meter, and the workspace's button and the "+" stay as whole as without
    /// it.
    #[gpui_kit::test]
    fn it_yields_before_the_tabs_and_the_workspaces_buttons(cx: &mut TestAppContext) {
        // 720 px is the window's minimum width.
        let widths = || (720..=1600).step_by(40).map(|width| width as f32);
        let mut cut = Vec::new();
        for scale in [0.8, 1., 1.25, 1.5] {
            for tabs in [TabLayout::Horizontal, TabLayout::Vertical] {
                for language in ["en", "es"] {
                    let told = Told::default();
                    told.say(app_alone(9., 2600 * MB));
                    let (workspace, mut cx) = window(&told, None, 1600., scale, cx);
                    cx.update(|_, cx| {
                        language::use_for_test(language, cx);
                        workspace.update(cx, |ws, cx| ws.set_tab_layout(tabs, cx));
                    });
                    let shown = |cx: &mut VisualTestContext| -> Vec<_> {
                        widths()
                            .map(|width| {
                                cx.simulate_resize(size(px(width), px(600.)));
                                draw(cx);
                                left(&workspace, scale, cx)
                            })
                            .collect()
                    };
                    let off = shown(&mut cx);
                    turn(on(), &mut cx);
                    let with = shown(&mut cx);
                    assert_eq!(cx.update(|_, cx| drawn(cx)), Fit::Full, "the widest");
                    for (width, (off, on)) in widths().zip(off.iter().zip(&with)) {
                        let at = format!("{width} px at {scale}, {tabs:?}, {language}");
                        if on.1 != off.1 {
                            cut.push(format!("{at}: buttons {:?} of {:?}", on.1, off.1));
                        }
                        if tabs == TabLayout::Horizontal && on.0 < off.0.min(px(200. * scale)) {
                            cut.push(format!("{at}: tabs {:?} of {:?}", on.0, off.0));
                        }
                    }
                    close(&mut cx);
                }
            }
        }
        assert!(cut.is_empty(), "{}:\n{}", cut.len(), cut.join("\n"));
    }

    /// The window's width where the title bar has `room` (px at 100 %): each
    /// system's own window buttons take some more.
    fn with_room(room: f32, scale: f32, cx: &mut VisualTestContext) -> Pixels {
        let window = cx.update(|window, _| window.viewport_size().width);
        let left = cx.debug_bounds("command-center-entry").unwrap().left();
        let right = cx.debug_bounds("title-bar-actions").unwrap().right();
        let system = window - (right - left) - px(8. * scale);
        system + px(room * scale)
    }

    /// S1, S7: beside the other buttons, in every window and interface size.
    /// Where there is little room the figures go first, then the icons, and
    /// no button is lost or moved by it, whatever the figures say.
    #[gpui_kit::test]
    fn it_yields_before_any_button_and_moves_none(cx: &mut TestAppContext) {
        use Fit::{Full, Hidden, Icons};
        let rooms = [(1300., Full), (1150., Full), (840., Icons), (700., Hidden)];
        for scale in [0.8, 1., 1.5] {
            for (room, expected) in rooms {
                let told = Told::default();
                told.say(app_alone(9., 2600 * MB));
                let (_, mut cx) = window(&told, None, 1600., scale, cx);
                let width = with_room(room, scale, &mut cx);
                cx.simulate_resize(size(width, px(600.)));
                draw(&mut cx);
                let off = essentials(&mut cx);
                let rem = cx.update(|window, _| window.rem_size());
                assert_eq!(rem, px(16. * scale));
                turn(on(), &mut cx);
                wait(2, &mut cx);
                let small = essentials(&mut cx);
                let fit = cx.update(|_, cx| drawn(cx));
                let at = format!("{room} px at {scale}");
                assert_eq!(fit, expected, "{at}");
                for ((before, whole), (now, still)) in off.iter().zip(&small) {
                    assert!(!whole || *still, "{at}: a button is lost");
                    assert_eq!(before.right(), now.right(), "{at}: a button moved");
                }
                assert_eq!(off[0].0, small[0].0, "{at}: the terminal's moved");
                assert_eq!(
                    cx.debug_bounds("resource-meter").is_some(),
                    fit != Fit::Hidden,
                    "{at}"
                );
                if let Some(meter) = cx.debug_bounds("resource-meter") {
                    assert!(meter.right() <= small[0].0.left(), "{at}");
                }

                told.say(app_alone(100., 15900 * MB));
                wait(5, &mut cx);
                if fit != Fit::Hidden {
                    assert!(cx.update(|_, cx| says(cx)).contains("100\u{a0}%"), "{at}");
                }
                assert_eq!(essentials(&mut cx), small, "{at}: the figures move it");
                close(&mut cx);
            }
        }
    }

    /// S7: following a window resized, in both directions.
    #[gpui_kit::test]
    fn it_follows_the_window(cx: &mut TestAppContext) {
        let told = Told::default();
        told.say(app_alone(9., GB));
        let (_, mut cx) = window(&told, None, 1200., 1., cx);
        turn(on(), &mut cx);
        let rooms = (0..=16).map(|step| 1180. - 50. * step as f32);
        let mut seen = Vec::new();
        for room in rooms.clone().chain(rooms.rev()) {
            let width = with_room(room, 1., &mut cx);
            cx.simulate_resize(size(width, px(600.)));
            draw(&mut cx);
            let fit = cx.update(|_, cx| drawn(cx));
            assert_eq!(
                cx.debug_bounds("resource-meter").is_some(),
                fit != Fit::Hidden
            );
            seen.push(fit);
            // Out of sight, it isn't measured.
            let every = cx.update(|_, cx| measuring(cx));
            assert_eq!(every.is_some(), fit != Fit::Hidden, "{room}");
        }
        // The same on the way back.
        let back: Vec<Fit> = seen.iter().rev().copied().collect();
        assert_eq!(seen, back);
        assert_eq!((seen[0], seen[16]), (Fit::Full, Fit::Hidden));
        assert!(seen.contains(&Fit::Icons));
    }

    /// S8, S10: whatever the width, one draw after it changes settles what
    /// fits: at none does the meter come and go for ever, each time drawing
    /// the whole window again and starting to measure anew.
    #[gpui_kit::test]
    fn what_fits_settles_at_every_width(cx: &mut TestAppContext) {
        // Around where it changes, with the tabs at the top and at the side.
        use TabLayout::{Horizontal, Vertical};
        for (scale, tabs, widths) in [
            (1., Horizontal, 720..1130),
            (1.1, Horizontal, 900..1260),
            (1.5, Horizontal, 1220..1640),
            (1.5, Vertical, 760..1060),
        ] {
            let told = Told::default();
            told.say(app_alone(9., GB));
            let (workspace, mut cx) = window(&told, None, 1000., scale, cx);
            cx.update(|_, cx| workspace.update(cx, |ws, cx| ws.set_tab_layout(tabs, cx)));
            turn(on(), &mut cx);
            let asked = Rc::new(Cell::new((0, 0)));
            let _asked = cx.update(|_, cx| {
                let asked = asked.clone();
                cx.observe(&workspace, move |_, _| {
                    let (width, times) = asked.get();
                    // Going round, it would never come to rest.
                    assert!(times < 20, "at {scale}, {width} px it never settles");
                    asked.set((width, times + 1));
                })
            });
            for width in widths {
                asked.set((width, 0));
                cx.simulate_resize(size(px(width as f32), px(600.)));
                draw(&mut cx);
            }
            close(&mut cx);
        }
    }

    /// S8, S10: a reading with the same figures draws nothing; another one
    /// asks for one draw, of the meter and not of the workspace.
    #[gpui_kit::test]
    fn a_reading_draws_the_meter_only_when_its_figures_change(cx: &mut TestAppContext) {
        let told = Told::default();
        told.say(app_alone(9., GB));
        let (workspace, mut cx) = window(&told, None, 1400., 1.1, cx);
        turn(on(), &mut cx);
        wait(2, &mut cx);
        let (meter, whole) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
        let _asked = cx.update(|_, cx| {
            let (meter, whole) = (meter.clone(), whole.clone());
            [
                resource_meter::tests::notified(move || meter.set(meter.get() + 1), cx),
                cx.observe(&workspace, move |_, _| whole.set(whole.get() + 1)),
            ]
        });
        let reads = told.reads();
        // Within what the figures round to.
        told.say(app_alone(9.2, GB + MB));
        wait(20, &mut cx);
        assert!(told.reads() >= reads + 3);
        assert_eq!((meter.get(), whole.get()), (0, 0));
        told.say(app_alone(20., 2 * GB));
        wait(20, &mut cx);
        assert_eq!((meter.get(), whole.get()), (1, 0));
    }

    /// Open, the tooltip says what the bar says as it changes, and nothing is
    /// measured more often for it.
    #[gpui_kit::test]
    fn the_open_tooltip_follows_the_bar(cx: &mut TestAppContext) {
        let told = Told::default();
        told.say(app_alone(9., 1400 * MB));
        let (_, mut cx) = window(&told, None, 1400., 1., cx);
        turn(on(), &mut cx);
        wait(2, &mut cx);
        let tooltip = |cx: &mut VisualTestContext| {
            let says = cx.update(|_, cx| says(cx));
            let selector: &'static str = format!("resource-meter-tooltip: {says}").leak();
            (cx.debug_bounds(selector).is_some(), says)
        };
        assert!(!tooltip(&mut cx).0, "nobody asked for it");
        let meter = cx.debug_bounds("resource-meter").unwrap().center();
        cx.simulate_mouse_move(meter, None, Modifiers::none());
        wait(2, &mut cx);
        let (open, before) = tooltip(&mut cx);
        assert!(open, "no tooltip with {before:?}");

        let reads = told.reads();
        told.say(app_alone(4., 2200 * MB));
        wait(10, &mut cx);
        let (follows, now) = tooltip(&mut cx);
        assert_ne!(now, before);
        assert!(follows, "the bar says {now:?}, the tooltip doesn't");
        assert_eq!(told.reads(), reads + 2, "every 5 s, as without it");
    }

    /// Minimized or covered whole, nobody sees the figures: nothing is
    /// measured until the window is seen again, and what it said stays
    /// meanwhile.
    #[gpui_kit::test]
    fn it_rests_while_the_window_is_not_seen(cx: &mut TestAppContext) {
        let told = Told::default();
        told.say(app_alone(9., GB));
        let (_, mut cx) = window(&told, None, 1400., 1., cx);
        turn(on(), &mut cx);
        wait(7, &mut cx);
        let every = |cx: &mut VisualTestContext| cx.update(|_, cx| measuring(cx));
        let (reads, before) = (told.reads(), cx.update(|_, cx| says(cx)));

        cx.simulate_visibility_change(WindowVisibility::Hidden);
        assert_eq!(every(&mut cx), None);
        told.say(app_alone(50., 2 * GB));
        cx.executor().advance_clock(Duration::from_secs(60));
        cx.run_until_parked();
        assert_eq!(told.reads(), reads);
        assert_eq!(cx.update(|_, cx| rows(cx)).len(), 1, "what it knew stays");

        cx.simulate_visibility_change(WindowVisibility::Visible);
        draw(&mut cx);
        assert_eq!(every(&mut cx), Some(Duration::from_secs(5)));
        // The CPU takes two readings: until then, the last figures.
        assert_eq!(told.reads(), reads + 1);
        assert_eq!(cx.update(|_, cx| says(cx)), before);
        wait(1, &mut cx);
        assert_eq!(told.reads(), reads + 2);
        let now = cx.update(|_, cx| says(cx));
        assert!(now.contains("50\u{a0}%"), "{now}");

        // Turned off meanwhile, it stays off.
        cx.simulate_visibility_change(WindowVisibility::Hidden);
        cx.update(|_, cx| resource_meter::set(on().turned(false), cx));
        cx.simulate_visibility_change(WindowVisibility::Visible);
        draw(&mut cx);
        assert_eq!(every(&mut cx), None);
        assert!(cx.update(|_, cx| rows(cx)).is_empty());
    }

    /// What it saw before resting, it knows after: a process that can't tell
    /// who started it was under the app.
    #[gpui_kit::test]
    fn after_resting_it_knows_whom_it_saw(cx: &mut TestAppContext) {
        let told = Told::default();
        let app = || process(APP, 1, 0., 99 * MB);
        let last = || process(12, 11, 0., 30 * MB);
        told.say(vec![app(), process(11, APP, 0., MB), last()]);
        told.asks(12, Said::Unknown);
        let (_, mut cx) = window(&told, None, 1400., 1., cx);
        turn(on(), &mut cx);
        wait(1, &mut cx);
        cx.simulate_visibility_change(WindowVisibility::Hidden);
        told.say(vec![app(), last()]);
        wait(10, &mut cx);
        cx.simulate_visibility_change(WindowVisibility::Visible);
        wait(2, &mut cx);
        let row = |name: &str, about: &str, mb| (name.into(), about.into(), mb);
        assert_eq!(
            cx.update(|_, cx| rows(cx)),
            [
                row("La app", "ventanas y dibujo", 99),
                row("Quedó en marcha", "de comandos que ya terminaron", 30),
            ]
        );
    }

    /// The detail's own window, opened from the bar's one.
    fn own_window(cx: &mut VisualTestContext) -> AnyWindowHandle {
        press("resource-meter", cx);
        press("resource-meter-window", cx);
        cx.update(|_, cx| {
            let mut own = cx.windows().into_iter();
            own.find(|own| crate::shared::ui::is_side_window(own.window_id(), cx))
                .expect("its window")
        })
    }

    /// With the main window minimized and the detail's own in sight somebody
    /// looks: it goes on. It rests with neither in sight.
    #[gpui_kit::test]
    fn it_goes_on_while_the_details_window_is_seen(cx: &mut TestAppContext) {
        let told = Told::default();
        told.say(app_alone(9., GB));
        let (_, mut cx) = window(&told, None, 1400., 1., cx);
        turn(on(), &mut cx);
        let own = own_window(&mut cx);
        let there = VisualTestContext::from_window(own, &cx);
        wait(2, &mut cx);
        let seconds = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            cx.update(|_, cx| measuring(cx))
                .map(|every| every.as_secs())
        };
        use WindowVisibility::{Hidden, Visible};
        cx.simulate_visibility_change(Hidden);
        assert_eq!(seconds(&mut cx), Some(2));
        let reads = told.reads();
        wait(4, &mut cx);
        assert_eq!(told.reads(), reads + 2);

        there.simulate_visibility_change(Hidden);
        assert_eq!(seconds(&mut cx), None);
        let reads = told.reads();
        wait(20, &mut cx);
        assert_eq!(told.reads(), reads);
        // Only the bar's figures in sight, then both.
        cx.simulate_visibility_change(Visible);
        assert_eq!(seconds(&mut cx), Some(5));
        there.simulate_visibility_change(Visible);
        assert_eq!(seconds(&mut cx), Some(2));
    }

    /// S6, S8: off, nothing runs; with the bar every 5 s; with the detail
    /// every 2 s; and nothing again once it is off.
    #[gpui_kit::test]
    fn it_measures_only_for_who_looks(cx: &mut TestAppContext) {
        let told = Told::default();
        told.say(app_alone(9., GB));
        let (_, mut cx) = window(&told, None, 1400., 1., cx);
        let every = |cx: &mut VisualTestContext| cx.update(|_, cx| measuring(cx));
        assert_eq!(every(&mut cx), None);
        wait(60, &mut cx);
        assert_eq!(told.reads(), 0, "off, nothing is measured");
        assert!(cx.debug_bounds("resource-meter").is_none());

        turn(on(), &mut cx);
        assert_eq!(every(&mut cx), Some(Duration::from_secs(5)));
        // One at once and another for the CPU, a second later.
        assert_eq!(told.reads(), 1);
        wait(1, &mut cx);
        assert_eq!(told.reads(), 2);
        wait(20, &mut cx);
        assert_eq!(told.reads(), 6);

        press("resource-meter", &mut cx);
        assert_eq!(every(&mut cx), Some(Duration::from_secs(2)));
        assert_eq!(told.reads(), 7, "the detail opens with what there is now");
        wait(10, &mut cx);
        assert_eq!(told.reads(), 12);
        press("resource-meter", &mut cx);
        assert_eq!(every(&mut cx), Some(Duration::from_secs(5)));

        turn(on().turned(false), &mut cx);
        assert_eq!(every(&mut cx), None);
        let reads = told.reads();
        wait(60, &mut cx);
        assert_eq!(told.reads(), reads);
        assert!(cx.debug_bounds("resource-meter").is_none());
    }

    /// S4: a press opens the detail and another one, or Esc, closes it.
    #[gpui_kit::test]
    fn a_press_opens_the_detail_and_a_press_or_esc_closes_it(cx: &mut TestAppContext) {
        let told = Told::default();
        told.say(vec![
            process(APP, 1, 12., 99 * MB),
            process(SERVER, 1, 0., 15 * MB),
        ]);
        let (_, mut cx) = window(&told, None, 1400., 1., cx);
        turn(on(), &mut cx);
        wait(1, &mut cx);
        let shown = |cx: &mut VisualTestContext| {
            let open = cx.update(|_, cx| is_open(cx));
            assert_eq!(open, cx.debug_bounds("resource-meter-detail").is_some());
            // The web pages step aside for it.
            let covers = cx.update(|_, cx| crate::features::browser::popovers_open(cx));
            assert_eq!(open, covers);
            open
        };
        assert!(!shown(&mut cx));
        press("resource-meter", &mut cx);
        assert!(shown(&mut cx));
        let names = cx.update(|_, cx| rows(cx));
        let row = |name: &str, about: &str, mb| (name.into(), about.into(), mb);
        assert_eq!(
            names,
            [
                row("La app", "ventanas y dibujo", 99),
                row("El servidor", "guarda tus sesiones", 15)
            ]
        );
        let detail = cx.debug_bounds("resource-meter-detail").unwrap();
        for selector in [
            "resource-meter-detail-cpu",
            "resource-meter-detail-memory",
            "resource-meter-row-0",
            "resource-meter-row-1",
            "resource-meter-window",
            "resource-meter-hide",
        ] {
            let bounds = cx.debug_bounds(selector).expect(selector);
            assert!(bounds.left() >= detail.left() && bounds.right() <= detail.right());
            assert!(bounds.bottom() <= detail.bottom(), "{selector}");
        }
        press("resource-meter", &mut cx);
        assert!(!shown(&mut cx));
        press("resource-meter", &mut cx);
        cx.simulate_keystrokes("escape");
        draw(&mut cx);
        assert!(!shown(&mut cx));
        // The app and the server have no tab: a press stays there.
        press("resource-meter", &mut cx);
        press("resource-meter-row-0", &mut cx);
        assert!(shown(&mut cx));
    }

    /// S4, S7: the detail fits in the narrowest window with the meter in
    /// sight and with a big interface.
    #[gpui_kit::test]
    fn the_detail_stays_in_the_window(cx: &mut TestAppContext) {
        for (from, scale) in [(400, 0.8), (400, 1.), (400, 1.5), (1400, 1.5)] {
            let told = Told::default();
            told.say(app_alone(9., GB));
            let (workspace, mut cx) = window(&told, None, 1400., scale, cx);
            // The tabs at the side leave it the most room.
            cx.update(|_, cx| {
                workspace.update(cx, |ws, cx| ws.set_tab_layout(TabLayout::Vertical, cx))
            });
            turn(on(), &mut cx);
            let mut widths = (from..=1400).step_by(20).map(|width| width as f32);
            let shows = |width: &f32| {
                cx.simulate_resize(size(px(*width), px(600.)));
                draw(&mut cx);
                cx.update(|_, cx| drawn(cx)) != Fit::Hidden
            };
            let width = widths.find(shows).expect("it shows");
            press("resource-meter", &mut cx);
            let at = format!("{width} px at {scale}");
            let state = cx.update(|_, cx| (is_open(cx), drawn(cx)));
            let detail = cx.debug_bounds("resource-meter-detail");
            let detail = detail.unwrap_or_else(|| panic!("{at}: {state:?}"));
            assert!(
                detail.left() >= px(0.) && detail.right() <= px(width),
                "{width} px at {scale}: {detail:?}"
            );
            for selector in ["resource-meter-window", "resource-meter-hide"] {
                let button = cx.debug_bounds(selector).expect(selector);
                assert!(button.right() <= detail.right(), "{width} px at {scale}");
            }
            close(&mut cx);
        }
    }

    /// S5, S6: "Quitar de la barra" turns it off, saved, and it isn't
    /// measured any more.
    #[gpui_kit::test]
    fn removing_it_from_the_bar_is_saved(cx: &mut TestAppContext) {
        let dir = crate::TestDir::new();
        let store = dir.0.join("settings.json");
        let told = Told::default();
        told.say(app_alone(9., GB));
        let (_, mut cx) = window(&told, Some(store.clone()), 1400., 1., cx);
        turn(on(), &mut cx);
        press("resource-meter", &mut cx);
        press("resource-meter-hide", &mut cx);
        assert!(cx.debug_bounds("resource-meter").is_none());
        assert!(cx.debug_bounds("resource-meter-detail").is_none());
        assert_eq!(
            cx.update(|_, cx| (is_open(cx), measuring(cx))),
            (false, None)
        );
        assert!(!cx.update(|_, cx| crate::features::browser::popovers_open(cx)));
        let saved = themes::read_key(&store, gentle_core::resource_meter::KEY).unwrap();
        assert_eq!(saved["show"], false);
        // As the next launch reads it.
        cx.update(|_, cx| {
            watch(Some(store.clone()), &told, cx);
            assert!(!setting(cx).measures());
        });
    }

    /// S5: the detail in a window of its own goes on with the bar off, and
    /// closing it ends the measuring.
    #[gpui_kit::test]
    fn the_detail_goes_on_in_its_own_window(cx: &mut TestAppContext) {
        let told = Told::default();
        told.say(app_alone(9., GB));
        let (_, mut cx) = window(&told, None, 1400., 1., cx);
        let main = cx.update(|window, _| window.window_handle());
        let windows = cx.update(|_, cx| cx.windows().len());
        turn(on(), &mut cx);
        press("resource-meter", &mut cx);
        press("resource-meter-window", &mut cx);
        assert!(!cx.update(|_, cx| is_open(cx)), "the popover gives way");
        let own = cx.update(|_, cx| {
            assert_eq!(cx.windows().len(), windows + 1);
            assert_eq!(crate::shared::ui::main_window(cx), Some(main));
            let mut own = cx.windows().into_iter();
            own.find(|own| crate::shared::ui::is_side_window(own.window_id(), cx))
                .expect("its window")
        });
        let mut there = VisualTestContext::from_window(own, &cx);
        draw(&mut there);
        for selector in ["resource-meter-row-0", "resource-meter-hide"] {
            assert!(there.debug_bounds(selector).is_some(), "{selector}");
        }
        assert!(there.debug_bounds("resource-meter-window").is_none());

        // Off from there: gone from the bar at once, and it goes on here.
        press("resource-meter-hide", &mut there);
        draw(&mut cx);
        assert!(cx.debug_bounds("resource-meter").is_none());
        let every = |cx: &mut VisualTestContext| cx.update(|_, cx| measuring(cx));
        assert_eq!(every(&mut cx), Some(Duration::from_secs(2)));
        draw(&mut there);
        assert!(there.debug_bounds("resource-meter-hide").is_none());
        let reads = told.reads();
        wait(4, &mut cx);
        assert_eq!(told.reads(), reads + 2);

        there.update(|window, _| window.remove_window());
        cx.run_until_parked();
        assert_eq!(every(&mut cx), None);
        assert_eq!(cx.update(|_, cx| cx.windows().len()), windows);
    }

    /// A palette command turns it on and off.
    #[gpui_kit::test]
    fn the_palette_turns_it_on_and_off(cx: &mut TestAppContext) {
        let told = Told::default();
        told.say(app_alone(9., GB));
        let (workspace, mut cx) = window(&told, None, 1400., 1., cx);
        for show in [true, false] {
            cx.update(|window, cx| {
                workspace.update(cx, |ws, cx| {
                    ws.run_palette_action(PaletteAction::ShowResourceMeter(show), window, cx)
                })
            });
            draw(&mut cx);
            assert_eq!(cx.debug_bounds("resource-meter").is_some(), show);
        }
    }

    #[cfg(unix)]
    mod served {
        use gpui_kit::{AppContext as _, Focusable as _};
        use pi_rpc::remote::relay::{Activity, SessionInfo};

        use super::super::super::all_sessions::tests::{listed, serve};
        use super::super::super::command_center::tests::{act, change_saved, launched};
        use super::super::super::{NewTerminalTab, PaneKind, Space};
        use super::*;
        use crate::features::terminal::TerminalView;

        fn runs(id: &str, pid: Option<u32>, cwd: &str) -> SessionInfo {
            SessionInfo {
                pid,
                ..listed(id, Activity::Idle, Some(cwd))
            }
        }

        fn table() -> Vec<gentle_core::diagnostics::Process> {
            vec![
                process(APP, 1, 12., 99 * MB),
                process(SERVER, 1, 0., 15 * MB),
                process(21, SERVER, 76., 2000 * MB),
                process(22, SERVER, 0., 156 * MB),
                process(23, 21, 0., 48 * MB),
            ]
        }

        fn names(cx: &mut VisualTestContext) -> Vec<(String, String, u64)> {
            cx.update(|_, cx| rows(cx))
        }

        fn row(name: &str, about: &str, mb: u64) -> (String, String, u64) {
            (name.into(), about.into(), mb)
        }

        /// S4, S9: each conversation of this computer by its title and its
        /// workspace, whether its tab is open or not, and never one of
        /// another machine; a press on it goes to its tab.
        #[gpui_kit::test]
        fn conversations_are_named_and_a_press_goes_to_their_tab(cx: &mut TestAppContext) {
            let told = Told::default();
            told.say(table());
            cx.update(|cx| watch(None, &told, cx));
            let (workspace, mut cx, started) = launched(cx);
            let inside = std::env::temp_dir().to_string_lossy().into_owned();
            // The other machine's pid is one of this computer's by chance.
            let (_dir, _, _servers) = serve(
                vec![
                    runs("surface", Some(21), &inside),
                    runs("pending", Some(22), &inside),
                ],
                vec![runs("far", Some(APP), &inside)],
                &mut cx,
            );
            act(&workspace, &mut cx, |ws, _, _| {
                change_saved(ws, 21, |pane| {
                    pane.served = Some("surface".into());
                    pane.title = Some("Surface panes".into());
                });
            });
            cx.simulate_resize(size(px(1400.), px(900.)));
            turn(on(), &mut cx);
            wait(1, &mut cx);
            assert_eq!(
                names(&mut cx),
                [
                    row("Surface panes", "B", 2048),
                    row("pending", "A", 156),
                    row("The app", "windows and drawing", 99),
                    row("The server", "keeps your sessions", 15),
                ]
            );
            let figures = "Gentle Shell uses 9% of the CPU and 2.3\u{a0}GB of memory";
            cx.update(|_, cx| assert_eq!(says(cx), on_this_system(figures, cx)));

            assert_eq!(started.get(), 0, "measuring starts no agent");
            press("resource-meter", &mut cx);
            press("resource-meter-row-0", &mut cx);
            assert!(!cx.update(|_, cx| is_open(cx)));
            workspace.read_with(&cx, |ws, _| {
                assert_eq!((ws.current, ws.tab().unwrap().id), (1, 21));
                assert!(ws.home.is_none());
            });
        }

        /// What a command left running after it ended goes to the
        /// conversation whose file it has, its agent asleep or not, where a
        /// press goes too; when nobody knows whose it is, to a row of its
        /// own.
        #[gpui_kit::test]
        fn what_was_left_running_goes_to_its_conversation(cx: &mut TestAppContext) {
            let told = Told::default();
            let mut left = table();
            left.retain(|process| process.pid != 22);
            left.extend([
                process(31, 99, 0., 600 * MB),
                process(32, 99, 0., 300 * MB),
                process(33, 32, 0., MB),
                process(34, 99, 0., 40 * MB),
                process(35, 99, 0., 9000 * MB),
            ]);
            told.say(left);
            told.ours(31, &["/talks/surface.jsonl"]);
            told.ours(32, &["/talks/pending.jsonl"]);
            told.ours(34, &[]);
            cx.update(|cx| watch(None, &told, cx));
            let (workspace, mut cx, _) = launched(cx);
            let inside = std::env::temp_dir().to_string_lossy().into_owned();
            let talk = |id: &str, pid: Option<u32>| SessionInfo {
                session_file: Some(format!("/talks/{id}.jsonl")),
                hibernated: pid.is_none(),
                ..runs(id, pid, &inside)
            };
            let sessions = vec![talk("surface", Some(21)), talk("pending", None)];
            let _served = serve(sessions, vec![], &mut cx);
            act(&workspace, &mut cx, |ws, _, _| {
                change_saved(ws, 21, |pane| {
                    pane.served = Some("pending".into());
                    pane.title = Some("Pending changes".into());
                });
            });
            cx.simulate_resize(size(px(1400.), px(900.)));
            turn(on(), &mut cx);
            let rows: Vec<_> = (names(&mut cx).into_iter())
                .map(|(name, _, mb)| (name, mb))
                .collect();
            let expected = [
                ("surface", 2648),
                ("Pending changes", 301),
                ("The app", 99),
                ("Left running", 40),
                ("The server", 15),
            ];
            assert_eq!(rows, expected.map(|(name, mb)| (name.to_owned(), mb)));
            assert_eq!(names(&mut cx)[3].1, "by commands that ended");
            let total: u64 = expected.iter().map(|(_, mb)| mb).sum();
            let total = format!("{:.1}\u{a0}GB", total as f32 / 1024.);
            let says = cx.update(|_, cx| says(cx));
            assert!(says.contains(&total), "{says}: {total}");

            press("resource-meter", &mut cx);
            press("resource-meter-row-1", &mut cx);
            workspace.read_with(&cx, |ws, _| {
                assert_eq!((ws.current, ws.tab().unwrap().id), (1, 21));
            });
        }

        /// S4: from the detail's own window too, which leaves the main one in
        /// front of whatever covered it.
        #[gpui_kit::test]
        fn a_press_in_its_own_window_goes_to_the_tab(cx: &mut TestAppContext) {
            let told = Told::default();
            told.say(table());
            cx.update(|cx| watch(None, &told, cx));
            let (workspace, mut cx, _) = launched(cx);
            let inside = std::env::temp_dir().to_string_lossy().into_owned();
            let _served = serve(vec![runs("surface", Some(21), &inside)], vec![], &mut cx);
            act(&workspace, &mut cx, |ws, _, _| {
                change_saved(ws, 12, |pane| pane.served = Some("surface".into()));
            });
            cx.simulate_resize(size(px(1400.), px(900.)));
            turn(on(), &mut cx);
            let own = own_window(&mut cx);
            let mut there = VisualTestContext::from_window(own, &cx);
            draw(&mut there);
            press("resource-meter-row-0", &mut there);
            draw(&mut cx);
            workspace.read_with(&cx, |ws, _| {
                assert_eq!((ws.current, ws.tab().unwrap().id), (0, 12));
            });
        }

        /// A server from before the list said each agent's process: its
        /// agents share one row, that goes nowhere.
        #[gpui_kit::test]
        fn an_older_servers_agents_share_a_row(cx: &mut TestAppContext) {
            let told = Told::default();
            told.say(table());
            cx.update(|cx| watch(None, &told, cx));
            let (_workspace, mut cx, _) = launched(cx);
            let _served = serve(
                vec![runs("surface", None, "/a"), runs("pending", None, "/b")],
                vec![],
                &mut cx,
            );
            cx.simulate_resize(size(px(1400.), px(900.)));
            turn(on(), &mut cx);
            assert_eq!(
                names(&mut cx),
                [
                    row("Agents", "of all your conversations", 2204),
                    row("The app", "windows and drawing", 99),
                    row("The server", "keeps your sessions", 15),
                ]
            );
        }

        /// S2, S4: a terminal is what runs in its shell, in its workspace;
        /// the real shell of a pane, found by its process.
        #[gpui_kit::test]
        fn a_terminal_is_its_shells_process(cx: &mut TestAppContext) {
            use crate::shared::pane::{PaneFactories, PaneItem};
            let told = Told::default();
            cx.update(|cx| watch(None, &told, cx));
            let (workspace, mut cx) = {
                cx.executor().allow_parking();
                let space = Space::new("api".into(), std::env::temp_dir());
                drawn_workspace(cx, space, 1400., 1.)
            };
            cx.update(|_, cx| {
                cx.set_reduce_motion(true);
                cx.set_global(PaneFactories {
                    terminal: Some(Rc::new(|cwd, window, cx| {
                        let shell = || ("/bin/sh".to_owned(), Vec::new());
                        let view = cx.new(|cx| TerminalView::with_shell(cwd, shell, window, cx));
                        PaneItem {
                            kind: PaneKind::Terminal,
                            focus: view.focus_handle(cx),
                            view: view.into(),
                            title: Rc::new(|_| "claude".into()),
                            unsaved: None,
                        }
                    })),
                    ..Default::default()
                });
            });
            act(&workspace, &mut cx, |ws, window, cx| {
                ws.on_new_terminal_tab(&NewTerminalTab, window, cx)
            });
            let places = workspace.read_with(&cx, |ws, cx| ws.measured_places(cx));
            let [terminal] = &places.known[..] else {
                panic!("one terminal: {places:?}");
            };
            assert_eq!(terminal.title, "Terminal");
            assert_eq!(terminal.about, ["api", "claude"]);
            let shell = terminal.known.pid.unwrap();
            let mark = terminal.known.mark.clone().unwrap();
            told.say(vec![
                process(APP, 1, 0., 99 * MB),
                process(shell, APP, 0., 2 * MB),
                // No real process, such as the next shell's, has this pid.
                process(u32::MAX, shell, 5., 116 * MB),
                // Left by a command that ended.
                process(u32::MAX - 1, 99, 0., 30 * MB),
            ]);
            told.ours(u32::MAX - 1, &[&mark]);
            turn(on(), &mut cx);
            assert_eq!(names(&mut cx)[0], row("Terminal", "api · claude", 148));

            // Another tab on screen; the press comes back to it.
            let pane = workspace.read_with(&cx, |ws, _| ws.focused_pane());
            act(&workspace, &mut cx, |ws, window, cx| {
                ws.on_new_terminal_tab(&NewTerminalTab, window, cx)
            });
            assert_ne!(workspace.read_with(&cx, |ws, _| ws.focused_pane()), pane);
            press("resource-meter", &mut cx);
            press("resource-meter-row-0", &mut cx);
            assert_eq!(workspace.read_with(&cx, |ws, _| ws.focused_pane()), pane);
            cx.update(|window, cx| {
                let focus = &workspace.read(cx).panes[&pane.unwrap()].item.focus;
                assert!(focus.contains_focused(window, cx), "with the keyboard");
            });
        }
    }

    /// A press where the detail isn't closes it, as every popover of the bar.
    #[gpui_kit::test]
    fn a_press_elsewhere_closes_the_detail(cx: &mut TestAppContext) {
        let told = Told::default();
        told.say(app_alone(9., GB));
        let (_, mut cx) = window(&told, None, 1400., 1., cx);
        turn(on(), &mut cx);
        press("resource-meter", &mut cx);
        cx.simulate_click(point(px(300.), px(500.)), Modifiers::none());
        draw(&mut cx);
        assert!(!cx.update(|_, cx| is_open(cx)));
        assert!(cx.debug_bounds("resource-meter-detail").is_none());
    }
}
