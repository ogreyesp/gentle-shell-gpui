//! One screen for each folder: its pane, its window, and the agents it
//! starts again.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::WindowExt as _;
use gpui_kit::{AppContext as _, Entity, Modifiers, TestAppContext, VisualTestContext, px, size};

use super::super::view::tests::{agent_window, assert_seated, seat_at_left};
use super::super::{PaneId, SavedState, Tab, TabState, Workspace};
use crate::features::palette::PaletteAction;
use crate::features::project::tests::Fake;
use crate::features::project::{self, ProjectView};
use crate::features::session::InertTestBackend;
use crate::shared::pane::{PaneFactories, PaneKind};

struct Test {
    ws: Entity<Workspace>,
    cx: VisualTestContext,
    agent: PaneId,
    fake: Arc<Fake>,
    /// The project's folder, which isn't the first agent's.
    folder: crate::TestDir,
}

fn start(cx: &mut TestAppContext) -> Test {
    let (ws, cx, _, agent) = agent_window(cx);
    let fake = Fake::new();
    let mut t = Test {
        ws,
        cx,
        agent,
        fake: fake.clone(),
        folder: crate::TestDir::new(),
    };
    t.cx.update(|_, cx| {
        cx.set_global(PaneFactories {
            project: Some(Rc::new(move |cwd, _, cx| {
                let view = cx.new(|cx| ProjectView::with_files(cwd, fake.files(), cx));
                project::pane_item(view, cx)
            })),
            ..Default::default()
        });
    });
    t.cx.simulate_resize(size(px(1300.), px(900.)));
    t.settle();
    t
}

impl Test {
    fn settle(&mut self) {
        for _ in 0..2 {
            self.cx.run_until_parked();
            self.cx.update(|window, cx| {
                window.refresh();
                let _ = window.draw(cx);
            });
        }
        self.cx.run_until_parked();
    }

    fn open(&mut self) {
        let folder = self.folder.0.clone();
        self.ws.update_in(&mut self.cx, |ws, window, cx| {
            ws.open_project(folder, window, cx)
        });
        self.settle();
    }

    fn pane(&mut self) -> Option<PaneId> {
        self.settle();
        self.ws.read_with(&self.cx, |ws, _| {
            let panes = ws.panes.iter();
            let mut projects = panes.filter(|(_, pane)| pane.item.kind == PaneKind::Project);
            let found = projects.next().map(|(id, _)| *id);
            assert!(projects.next().is_none(), "one for the folder");
            found
        })
    }

    fn view(&mut self) -> Entity<ProjectView> {
        let pane = self.pane().expect("its pane");
        self.ws
            .read_with(&self.cx, |ws, _| ws.panes[&pane].project_view().unwrap())
    }

    fn windows(&mut self) -> usize {
        self.settle();
        self.cx.windows().len()
    }

    fn click(&mut self, selector: &'static str) {
        self.cx.update(|window, cx| window.clear_notifications(cx));
        self.cx
            .executor()
            .advance_clock(std::time::Duration::from_secs(1));
        self.settle();
        click(&mut self.cx, selector);
        self.settle();
    }

    fn own_window(&mut self) -> VisualTestContext {
        self.settle();
        let main = self.cx.update(|window, _| window.window_handle());
        let own = self.cx.windows().into_iter().find(|w| *w != main);
        let mut own = VisualTestContext::from_window(own.expect("its window"), &self.cx);
        own.update(|window, _| window.activate_window());
        own.run_until_parked();
        own.update(|window, cx| {
            let _ = window.draw(cx);
        });
        own
    }

    fn focused(&mut self) -> Option<PaneId> {
        self.settle();
        self.ws.read_with(&self.cx, |ws, _| ws.focused_pane())
    }

    fn started(&mut self) -> usize {
        self.settle();
        self.cx
            .update(|_, cx| cx.global::<InertTestBackend>().0.get())
    }
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let at = cx.debug_bounds(selector).expect(selector).center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

#[gpui_kit::test]
fn there_is_one_for_each_folder(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.open();
    let pane = t.pane().expect("a pane");
    assert_eq!(t.focused(), Some(pane));
    let title = t.ws.read_with(&t.cx, |ws, _| ws.pane_title(pane));
    assert!(title.starts_with("Project · "), "{title}");
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.reveal_pane(ws.projects_agent(), window, cx)
    });
    assert_eq!(t.focused(), Some(t.agent));
    t.open();
    assert_eq!((t.pane(), t.focused()), (Some(pane), Some(pane)));
    // Another way in, for the agent's own folder: another one.
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.reveal_pane(ws.projects_agent(), window, cx);
        ws.run_palette_action(PaletteAction::Project, window, cx);
    });
    t.settle();
    t.ws.read_with(&t.cx, |ws, cx| {
        let shown = ws.panes[&ws.focused_pane().unwrap()].project_view();
        let agent = ws.panes[&t.agent].session.clone().unwrap();
        assert_eq!(shown.unwrap().read(cx).folder(), agent.read(cx).cwd());
        assert_eq!(ws.panes.len(), 3);
    });
}

#[gpui_kit::test]
fn its_pane_comes_back_with_its_folder(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.open();
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        let saved = serde_json::to_string(&ws.snapshot(cx)).unwrap();
        assert!(saved.contains(r#""kind":"project""#), "{saved}");
        let state: SavedState = serde_json::from_str(&saved).unwrap();
        for id in ws.panes.keys().copied().collect::<Vec<_>>() {
            ws.drop_pane(id, cx);
        }
        for (space, saved) in state.workspaces.into_iter().enumerate() {
            ws.spaces[space].tabs.clear();
            ws.spaces[space].active = 0;
            for saved in saved.tabs {
                let id = ws.alloc_id();
                ws.spaces[space].tabs.push(Tab {
                    id,
                    pinned: false,
                    state: TabState::Unbuilt(saved),
                });
            }
        }
        ws.activate(0, window, cx);
    });
    assert_eq!(t.pane(), None, "its tab wasn't shown yet");
    // Asked for, the saved one shows instead of a second one.
    t.open();
    let folder = t.folder.0.clone();
    let view = t.view();
    assert_eq!(
        view.read_with(&t.cx, |view, _| view.folder().to_path_buf()),
        folder
    );
    t.ws.read_with(&t.cx, |ws, _| assert_eq!(ws.spaces[0].tabs.len(), 2));
}

#[gpui_kit::test]
fn it_goes_to_a_window_and_back(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.open();
    t.click("project-switch-docs");
    let view = t.view();
    t.click("project-to-window");
    assert_eq!((t.pane(), t.windows()), (None, 2));
    let mut own = t.own_window();
    assert!(
        own.debug_bounds("project-footer").is_some(),
        "the same view"
    );
    // Asked for again, that window is the one.
    t.cx.update(|window, _| window.activate_window());
    t.open();
    assert_eq!((t.pane(), t.windows()), (None, 2));
    assert!(own.update(|window, _| window.is_window_active()));
    click(&mut own, "project-to-pane");
    assert_eq!(t.windows(), 1);
    assert_eq!(t.view(), view);
    assert_eq!(t.focused(), t.pane());
    assert!(t.cx.debug_bounds("project-footer").is_some());
    assert!(t.cx.update(|window, _| window.is_window_active()));
}

#[gpui_kit::test]
fn beside_a_pane_it_comes_back_there_and_closes(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.open();
    assert!(
        t.cx.debug_bounds("pane-close").is_none(),
        "alone in its tab"
    );
    let pane = t.pane().unwrap();
    seat_at_left(&t.ws, &mut t.cx, t.agent, pane);
    t.click("project-to-window");
    let mut own = t.own_window();
    assert!(own.debug_bounds("pane-close").is_none());
    click(&mut own, "project-to-pane");
    let pane = t.pane().unwrap();
    assert_seated(&t.ws, &mut t.cx, t.agent, pane);
    // It asks as before, with a switch moved.
    t.click("project-switch-docs");
    t.click("pane-close");
    assert!(t.cx.update(|window, cx| window.has_active_dialog(cx)));
    t.cx.update(|window, cx| window.close_all_dialogs(cx));
    t.click("project-discard");
    t.click("pane-close");
    assert_eq!((t.pane(), t.focused()), (None, Some(t.agent)));
}

#[gpui_kit::test]
fn closing_its_window_closes_it(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.open();
    t.click("project-to-window");
    let mut own = t.own_window();
    // With a switch moved it asks first.
    click(&mut own, "project-switch-docs");
    own.update(|window, cx| {
        window.dispatch_action(Box::new(super::super::ClosePane), cx);
    });
    own.run_until_parked();
    assert!(own.update(|window, cx| window.has_active_dialog(cx)));
    t.ws.read_with(&t.cx, |ws, cx| {
        assert_eq!(ws.unsaved_project_windows(cx), 1)
    });
    own.update(|window, cx| window.close_all_dialogs(cx));
    for _ in 0..3 {
        own.run_until_parked();
        own.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        own.update(|window, cx| {
            let _ = window.draw(cx);
        });
    }
    click(&mut own, "project-discard");
    t.ws.read_with(&t.cx, |ws, cx| {
        assert_eq!(ws.unsaved_project_windows(cx), 0)
    });
    own.update(|window, cx| {
        window.dispatch_action(Box::new(super::super::ClosePane), cx);
    });
    own.run_until_parked();
    assert_eq!((t.windows(), t.pane()), (1, None));
    let left = t.ws.read_with(&t.cx, |ws, _| ws.projects.windows.len());
    assert_eq!(left, 0);
    t.open();
    assert!(t.pane().is_some(), "a new one opens");
}

/// Its pane asks as a file with edits does, without offering to save them.
#[gpui_kit::test]
fn a_pane_with_switches_moved_asks_before_closing(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.open();
    let pane = t.pane().unwrap();
    t.click("project-switch-docs");
    t.ws.update_in(&mut t.cx, |ws, window, cx| ws.close_pane(pane, window, cx));
    t.settle();
    assert!(t.cx.update(|window, cx| window.has_active_dialog(cx)));
    assert_eq!(t.pane(), Some(pane));
}

#[gpui_kit::test]
fn applying_starts_again_the_agents_it_is_for(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let folder = t.folder.0.clone();
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.open_agent_tab(folder, window, cx);
    });
    assert_eq!(t.started(), 2, "one agent in each folder");
    t.open();
    t.click("project-switch-docs");
    assert_eq!((t.started(), t.fake.applied().len()), (2, 0));
    t.click("project-apply");
    assert_eq!(t.fake.applied().len(), 1);
    assert_eq!(t.started(), 3, "the folder's, once");
    // From its window too.
    t.click("project-to-window");
    let mut own = t.own_window();
    click(&mut own, "project-switch-confluence");
    own.update(|window, cx| {
        let _ = window.draw(cx);
    });
    click(&mut own, "project-apply");
    assert_eq!((t.started(), t.fake.applied().len()), (4, 2));
    // Saved for every project, it is every open agent's.
    click(&mut own, "project-switch-docs");
    let view =
        t.ws.read_with(&t.cx, |ws, _| ws.projects.windows[0].view.clone());
    view.update(&mut t.cx, |view, cx| {
        view.save_for(gentle_core::project_inventory::Scope::Everywhere, cx)
    });
    own.update(|window, cx| {
        let _ = window.draw(cx);
    });
    click(&mut own, "project-apply");
    assert_eq!((t.started(), t.fake.applied().len()), (6, 3));
}

#[gpui_kit::test]
fn it_lists_the_folders_conversations_the_last_used_first(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let folder = t.folder.0.clone();
    let mut agents = Vec::new();
    for _ in 0..2 {
        let folder = folder.clone();
        t.ws.update_in(&mut t.cx, |ws, window, cx| {
            ws.open_agent_tab(folder, window, cx)
        });
        agents.push(t.focused().unwrap());
    }
    t.open();
    let listed = |t: &mut Test| {
        let view = t.view();
        t.ws.update(&mut t.cx, |ws, cx| ws.tell_conversations(&view, cx));
        view.read_with(&t.cx, |view, _| view.open_conversations())
    };
    assert_eq!(listed(&mut t), [agents[1], agents[0]]);
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.reveal_pane(agents[0], window, cx)
    });
    t.settle();
    t.open();
    assert_eq!(listed(&mut t), [agents[0], agents[1]]);
}

/// Reopened once another one is open for the folder, that one shows.
#[gpui_kit::test]
fn reopening_it_never_makes_two(cx: &mut TestAppContext) {
    let mut t = start(cx);
    t.open();
    let closed = t.pane().unwrap();
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.close_pane(closed, window, cx)
    });
    assert_eq!(t.pane(), None);
    t.open();
    let open = t.pane();
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.reveal_pane(ws.projects_agent(), window, cx);
        ws.reopen_closed(window, cx);
    });
    assert_eq!((t.pane(), t.focused()), (open, open));
}

impl Workspace {
    /// The first agent, whose folder isn't the project's.
    fn projects_agent(&self) -> PaneId {
        let agents = self.panes.iter().filter(|(_, pane)| pane.session.is_some());
        agents.map(|(id, _)| *id).min().unwrap()
    }
}

/// Closed while its switches are being written, the change is made all the
/// same: nothing says it is lost, and its agents start again.
fn closed_while_it_applies(own_window: bool, cx: &mut TestAppContext) {
    let mut t = start(cx);
    let folder = t.folder.0.clone();
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.open_agent_tab(folder, window, cx);
    });
    t.open();
    let pane = t.pane().unwrap();
    let view = t.view();
    t.click("project-switch-docs");
    let before = t.started();
    let mut own = own_window.then(|| {
        t.click("project-to-window");
        t.own_window()
    });
    // Nothing runs until it settles: it is still applying when closed.
    view.update(&mut t.cx, |view, cx| view.start_applying(cx));
    match &mut own {
        Some(own) => own.update(|window, cx| {
            window.dispatch_action(Box::new(super::super::ClosePane), cx);
        }),
        None => {
            t.ws.update_in(&mut t.cx, |ws, window, cx| ws.close_pane(pane, window, cx));
        }
    }
    assert!(!t.cx.update(|window, cx| window.has_active_dialog(cx)));
    drop(view);
    assert_eq!((t.pane(), t.windows()), (None, 1));
    assert_eq!(t.fake.applied().len(), 1);
    assert_eq!(t.started(), before + 1);
}

#[gpui_kit::test]
fn closing_its_pane_while_it_applies_loses_nothing(cx: &mut TestAppContext) {
    closed_while_it_applies(false, cx);
}

#[gpui_kit::test]
fn closing_its_window_while_it_applies_loses_nothing(cx: &mut TestAppContext) {
    closed_while_it_applies(true, cx);
}

/// What failed with nobody looking is told in the main window.
#[gpui_kit::test]
fn a_failure_after_closing_it_is_told(cx: &mut TestAppContext) {
    use gentle_core::project_inventory::reasons::Refusal;

    let mut t = start(cx);
    // What closing it says, and what is said besides when it fails.
    let mut told = [None, Some(Refusal::Changed("settings.json".into()))].map(|fails| {
        t.open();
        let pane = t.pane().unwrap();
        let view = t.view();
        t.click("project-switch-docs");
        *t.fake.fails.lock().unwrap() = fails;
        t.cx.update(|window, cx| window.clear_notifications(cx));
        t.cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        t.settle();
        let before = t.cx.update(|window, cx| window.notifications(cx).len());
        assert_eq!(before, 0);
        view.update(&mut t.cx, |view, cx| view.start_applying(cx));
        t.ws.update_in(&mut t.cx, |ws, window, cx| ws.close_pane(pane, window, cx));
        drop(view);
        assert_eq!(t.pane(), None);
        t.cx.update(|window, cx| window.notifications(cx).len())
    });
    told[0] += 1;
    assert_eq!(told[0], told[1]);
}

/// The kinds of the panes there are.
fn kinds(t: &mut Test, kind: PaneKind) -> usize {
    t.settle();
    t.ws.read_with(&t.cx, |ws, _| {
        let panes = ws.panes.values();
        panes.filter(|pane| pane.item.kind == kind).count()
    })
}

#[gpui_kit::test]
fn a_file_of_the_screen_opens_as_any_other(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let file = t.folder.0.join("SKILL.md");
    std::fs::write(&file, "# Skill").unwrap();
    t.cx.update(|_, cx| {
        let mut factories = PaneFactories::get(cx);
        factories.file = Some(Rc::new(|path, _, cx| {
            let focus = cx.focus_handle();
            crate::shared::pane::PaneItem {
                kind: PaneKind::File,
                view: cx.new(|_| gpui_kit::Empty).into(),
                focus,
                title: Rc::new(move |_| path.display().to_string().into()),
                unsaved: None,
            }
        }));
        cx.set_global(factories);
    });
    t.open();
    let view = t.view();
    let ask = |t: &mut Test| {
        let file = file.clone();
        view.update(&mut t.cx, |_, cx| {
            cx.emit(project::ProjectEvent::Open(file))
        });
        t.settle();
    };
    ask(&mut t);
    assert_eq!(
        (kinds(&mut t, PaneKind::File), t.pane().is_some()),
        (1, true)
    );
    // From its own window it opens in the main one.
    t.click("project-to-window");
    ask(&mut t);
    assert_eq!((t.windows(), kinds(&mut t, PaneKind::File)), (2, 1));
}

#[gpui_kit::test]
fn the_right_rail_opens_it_beside_usage(cx: &mut TestAppContext) {
    use crate::features::workspaces::{LayoutProfiles, LayoutTool, ToolPlacement};
    let mut t = start(cx);
    let show = |t: &mut Test, usage: ToolPlacement| {
        let mut profiles = LayoutProfiles::default();
        profiles.current_mut().place(LayoutTool::Usage, usage);
        t.ws.update_in(&mut t.cx, |ws, window, cx| {
            ws.apply_presentation(profiles, window, cx)
        });
        t.settle();
    };
    // Usage has no name for tests: it is the one above.
    show(&mut t, ToolPlacement::Right);
    let button = t.cx.debug_bounds("rail-project").expect("its button");
    let rail = t.cx.debug_bounds("rail-usage").expect("Usage");
    assert!(rail.bottom() <= button.top() && button.top() - rail.bottom() < px(8.));
    // Wherever Usage is, there is a way in.
    show(&mut t, ToolPlacement::Hidden);
    assert!(t.cx.debug_bounds("rail-project").is_some());
    show(&mut t, ToolPlacement::Left);
    let left = t.cx.debug_bounds("rail-project").expect("one button");
    assert!(left.left() > px(600.), "it stays on the right");

    t.click("rail-project");
    let pane = t.pane().expect("the project's screen");
    assert_eq!(t.focused(), Some(pane));
    let root = t.ws.read_with(&t.cx, |ws, _| ws.root());
    let folder = t
        .view()
        .read_with(&t.cx, |view, _| view.folder().to_path_buf());
    assert_eq!(folder, root);
    // Pressed again it is still there, not another one nor closed.
    t.click("rail-project");
    assert_eq!(t.pane(), Some(pane));
}

#[gpui_kit::test]
fn the_sidebars_plus_opens_the_one_of_its_workspace(cx: &mut TestAppContext) {
    let mut t = start(cx);
    let at = gpui_kit::point(px(200.), px(200.));
    t.ws.update_in(&mut t.cx, |ws, window, cx| {
        ws.open_workspace_add_menu(0, at, window, cx)
    });
    t.settle();
    // New agent, New terminal, Continue last session, this one, and the
    // databases last.
    t.cx.simulate_keystrokes("up up enter");
    t.settle();
    assert!(t.pane().is_some(), "the project's screen");
    let root = t.ws.read_with(&t.cx, |ws, _| ws.spaces[0].root.clone());
    let folder = t
        .view()
        .read_with(&t.cx, |view, _| view.folder().to_path_buf());
    assert_eq!(folder, root);
}
