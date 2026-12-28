//! The screen's state: what was read, what narrows it and in which order, and
//! what it asks of the workspace. `view/render.rs` draws it, `view/list.rs`
//! says what the list shows.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gentle_core::artifacts::{Artifact, Key};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::ButtonVariant;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::notification::Notification;
use gpui_kit::*;

use super::{Conversation, store};
use crate::shared::{language, ui};

pub(super) mod list;
mod render;

pub use list::kind_name;
use list::{Order, counts, preview, rows};

/// How long after a change it reads again, once for a burst of them.
pub(super) const SOON: Duration = Duration::from_millis(200);

/// What the screen asks of the workspace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArtifactsEvent {
    /// Move it to a window of its own.
    ToWindow,
    /// Bring it back to a pane.
    ToPane,
    /// Open one: where it is already or, with a place, there.
    Open(Key, Option<Where>),
    /// Go to the conversation of one.
    Conversation(Key),
}

/// Where one was asked to open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Where {
    Pane,
    Window,
}

/// Where the list is drawn: one place at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Pane,
    Window,
}

/// Who has the project's artifacts: the app's folder, or a test's own. Its
/// calls block.
pub trait Library: Send + Sync {
    /// Those of `folder`, the last updated first.
    fn list(&self, folder: &Path) -> Vec<Artifact>;
    fn remove(&self, which: &Key) -> io::Result<()>;
    /// What is known of the conversation of `artifact`.
    fn conversation(&self, artifact: &Artifact) -> Conversation;
}

/// The one in the app's folder.
struct OnDisk(Option<PathBuf>);

impl Library for OnDisk {
    fn list(&self, folder: &Path) -> Vec<Artifact> {
        let data = self.0.as_deref();
        data.map_or_else(Vec::new, |data| store::list(data, folder))
    }

    fn remove(&self, which: &Key) -> io::Result<()> {
        let data = self.0.as_deref();
        store::remove(data.ok_or(io::ErrorKind::NotFound)?, which)
    }

    fn conversation(&self, artifact: &Artifact) -> Conversation {
        super::conversation(artifact)
    }
}

/// One of the list, with what was worked out of it as it was read.
pub(super) struct Listed {
    /// Without what it holds, which isn't drawn here.
    pub artifact: Artifact,
    pub preview: Option<list::Preview>,
    pub conversation: Conversation,
}

/// The search field, made in the window it is drawn in: it hears the keyboard
/// only there.
struct Field {
    window: WindowId,
    input: Entity<InputState>,
    _typed: Subscription,
}

pub struct ArtifactsView {
    folder: PathBuf,
    library: Arc<dyn Library>,
    focus: FocusHandle,
    place: Place,
    /// `None` until it is read.
    read: Option<Vec<Arc<Listed>>>,
    /// Something changed since, and nobody looked.
    stale: bool,
    /// A reading waits for [`SOON`] to pass.
    waiting: bool,
    on_screen: bool,
    /// The kind it is narrowed to.
    filter: Option<&'static str>,
    order: Order,
    query: String,
    search: Option<Field>,
    scroll: ScrollHandle,
    /// Each row's.
    rows: HashMap<Key, FocusHandle>,
    /// The row last scrolled to for the keyboard, and the one to scroll to
    /// once it is laid out.
    followed: Option<Key>,
    bring: Option<Key>,
    _read: Task<()>,
    _changes: Subscription,
}

impl EventEmitter<ArtifactsEvent> for ArtifactsView {}

impl ArtifactsView {
    pub fn new(folder: PathBuf, cx: &mut Context<Self>) -> Self {
        let library = Arc::new(OnDisk(store::data_dir(cx)));
        Self::over(folder, library, cx)
    }

    /// The same over `library`.
    pub fn over(folder: PathBuf, library: Arc<dyn Library>, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            folder,
            library,
            focus: cx.focus_handle(),
            place: Place::Pane,
            read: None,
            stale: false,
            waiting: false,
            on_screen: true,
            filter: None,
            order: Order::Updated,
            query: String::new(),
            search: None,
            scroll: ScrollHandle::new(),
            rows: HashMap::new(),
            followed: None,
            bring: None,
            _read: Task::ready(()),
            _changes: cx.observe_global::<store::Changed>(|this, cx| {
                this.stale = true;
                this.follow(cx);
            }),
        };
        this.refresh(cx);
        this
    }

    pub fn folder(&self) -> &Path {
        &self.folder
    }

    pub fn focus(&self) -> FocusHandle {
        self.focus.clone()
    }

    pub fn title(&self, cx: &App) -> SharedString {
        let kind = language::text(cx, "workspace.pane_kind.artifacts");
        let (_, name) = ui::split_path(&self.folder);
        format!("{kind} · {name}").into()
    }

    pub fn place(&self) -> Place {
        self.place
    }

    pub fn set_place(&mut self, place: Place, cx: &mut Context<Self>) {
        self.place = place;
        self.follow(cx);
        cx.notify();
    }

    /// Whether its pane is in the tab on screen. Told every frame.
    pub fn set_on_screen(&mut self, on_screen: bool, cx: &mut Context<Self>) {
        if self.on_screen != on_screen {
            self.on_screen = on_screen;
            self.follow(cx);
        }
    }

    /// Read again what changed, a moment from now, when somebody looks.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let seen = self.on_screen || self.place == Place::Window;
        if !self.stale || !seen || std::mem::replace(&mut self.waiting, true) {
            return;
        }
        self._read = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SOON).await;
            let _ = this.update(cx, |this, cx| {
                this.waiting = false;
                this.refresh(cx);
            });
        });
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.stale = false;
        let (library, folder) = (self.library.clone(), self.folder.clone());
        let work = move || {
            let read = library.list(&folder).into_iter().map(|mut artifact| {
                let preview = preview(&artifact);
                artifact.spec = serde_json::Value::Null;
                Arc::new(Listed {
                    conversation: library.conversation(&artifact),
                    artifact,
                    preview,
                })
            });
            read.collect::<Vec<_>>()
        };
        self._read = cx.spawn(async move |this, cx| {
            let read = cx.background_executor().spawn(async move { work() });
            let read = read.await;
            let _ = this.update(cx, |this, cx| {
                this.read = Some(read);
                // Its last one is gone: all of them, not none.
                if let Some(kind) = this.filter
                    && !counts(this.all()).iter().any(|(own, _)| own.id == kind)
                {
                    this.filter = None;
                }
                cx.notify();
            });
        });
    }

    fn all(&self) -> &[Arc<Listed>] {
        self.read.as_deref().unwrap_or_default()
    }

    /// The rows the filter and the search leave, in their order.
    fn shown(&self, cx: &App) -> Vec<Arc<Listed>> {
        let name = |kind: &str| kind_name(kind, cx);
        rows(self.all(), self.filter, &self.query, self.order, name)
    }

    /// Ask whether `listed` leaves the library.
    fn ask_to_remove(&self, listed: &Listed, window: &mut Window, cx: &mut Context<Self>) {
        let (which, view) = (listed.artifact.key(), cx.weak_entity());
        let name = super::title(&listed.artifact, cx);
        let title = language::text(cx, "artifacts.remove.title").replace("{name}", &name);
        let mut note = match &listed.conversation {
            Conversation::Here | Conversation::Unseen => {
                language::text(cx, "artifacts.remove.note")
            }
            Conversation::Gone => language::text(cx, "artifacts.remove.last"),
            Conversation::Elsewhere(machine) => {
                language::text(cx, "artifacts.remove.elsewhere").replace("{machine}", machine)
            }
        };
        if listed.artifact.edits.is_some() {
            let edits = language::text(cx, "artifacts.remove.edits");
            note = format!("{note} {edits}");
        }
        window.open_alert_dialog(cx, move |alert, _, cx| {
            let (which, view) = (which.clone(), view.clone());
            alert
                .bg(ui::popover_bg())
                .title(title.clone())
                .description(note.clone())
                .ok_text(language::text(cx, "artifacts.remove.ok"))
                .ok_variant(ButtonVariant::Danger)
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    let which = which.clone();
                    let _ = view.update(cx, |this, cx| this.remove(which, window, cx));
                    true
                })
        });
    }

    fn remove(&mut self, which: Key, window: &mut Window, cx: &mut Context<Self>) {
        // The row that had the keyboard goes.
        window.focus(&self.focus, cx);
        let library = self.library.clone();
        let name = store::record_name(&which.file, &which.id);
        cx.spawn_in(window, async move |_, cx| {
            let work = async move { library.remove(&which) };
            let removed = cx.background_executor().spawn(work).await;
            let _ = cx.update(|window, cx| match removed {
                Ok(()) => {
                    store::desk::forget(&name, cx);
                    store::changed(cx);
                }
                Err(error) => {
                    let failed = language::text(cx, "artifacts.remove.failed");
                    let note = Notification::warning(format!("{failed}: {error}"));
                    window.push_notification(note, cx);
                }
            });
        })
        .detach();
    }

    /// The search field for this window, with what was typed in the last one.
    fn search_field(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        let here = window.window_handle().window_id();
        let known = self.search.take().filter(|field| field.window == here);
        let field = known.unwrap_or_else(|| {
            let (hint, query) = (language::text(cx, "artifacts.search"), self.query.clone());
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(hint)
                    .default_value(query)
            });
            let heard = cx.subscribe(&input, |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.query = input.read(cx).value().to_string();
                    cx.notify();
                }
            });
            Field {
                window: here,
                input,
                _typed: heard,
            }
        });
        self.search.insert(field).input.clone()
    }
}
