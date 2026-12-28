//! A connection's form: what each engine asks for, an address pasted in its
//! place, and trying it. The password goes from its field to the keychain
//! and nowhere else: what is mirrored of the fields leaves it out.

use gentle_core::db::model::Tls;
use gentle_core::db::places::{Part, Wrong, has_password, misplaced, split_port};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::{Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;

use super::render::{Fit, action};
use super::words::{engine_name, problem_card, refused_said};
use super::*;
use crate::features::database::secrets::NoAddress;
use crate::shared::ui::ScrollArea as _;

/// The fields there are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum What {
    Name,
    Host,
    Port,
    User,
    Password,
    Database,
    Auth,
    Authority,
}

impl What {
    const ALL: [Self; 8] = [
        Self::Name,
        Self::Host,
        Self::Port,
        Self::User,
        Self::Password,
        Self::Database,
        Self::Auth,
        Self::Authority,
    ];

    fn id(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Host => "host",
            Self::Port => "port",
            Self::User => "user",
            Self::Password => "password",
            Self::Database => "database",
            Self::Auth => "auth",
            Self::Authority => "authority",
        }
    }

    /// What the screen calls it.
    fn label(self, is_file: bool, cx: &App) -> String {
        match self {
            Self::Name => language::text(cx, "database.form.name"),
            Self::Host => language::text(cx, "database.form.host"),
            Self::Port => language::text(cx, "database.form.port"),
            Self::User => language::text(cx, "database.form.user"),
            Self::Password => language::text(cx, "database.form.password"),
            Self::Database if is_file => language::text(cx, "database.form.file"),
            Self::Database => language::text(cx, "database.form.database"),
            Self::Auth => language::text(cx, "database.form.auth"),
            Self::Authority => language::text(cx, "database.form.authority"),
        }
    }
}

/// Why it isn't saved nor tried.
struct Refused {
    said: String,
    /// A password was in this field: it doesn't stay in sight.
    empties: Option<What>,
}

impl From<String> for Refused {
    fn from(said: String) -> Self {
        let empties = None;
        Self { said, empties }
    }
}

const ENGINES: [(Engine, &str); 4] = [
    (Engine::Postgres, "database-engine-postgres"),
    (Engine::MySql, "database-engine-mysql"),
    (Engine::Sqlite, "database-engine-sqlite"),
    (Engine::Mongo, "database-engine-mongo"),
];

pub(super) struct Form {
    /// As it is being written, all but the port and the password.
    to: Connection,
    port: String,
    /// It was there before.
    known: bool,
    fields: HashMap<What, Option<Field>>,
    /// The last thing it said, when nothing failed.
    said: Option<String>,
    problem: Option<DbProblem>,
    /// It is being tried or saved.
    busy: Option<(bool, Task<()>)>,
    /// While it is on screen: what is saved asks for it.
    here: Arc<()>,
    /// Its fields are about to show what it has now.
    shows: bool,
}

impl Form {
    fn new(to: Connection, known: bool) -> Self {
        Self {
            port: to.port.map(|port| port.to_string()).unwrap_or_default(),
            to,
            known,
            fields: HashMap::new(),
            said: None,
            problem: None,
            busy: None,
            here: Arc::default(),
            shows: false,
        }
    }

    fn value(&self, what: What) -> &str {
        match what {
            What::Name => &self.to.name,
            What::Host => &self.to.host,
            What::Port => &self.port,
            What::User => &self.to.user,
            What::Database => &self.to.database,
            What::Auth => &self.to.auth,
            What::Authority => self.to.authority.as_deref().unwrap_or_default(),
            // Nobody has it but its field.
            What::Password => "",
        }
    }

    fn set(&mut self, what: What, value: String) {
        match what {
            What::Name => self.to.name = value,
            What::Host => self.to.host = value,
            What::Port => self.port = value,
            What::User => self.to.user = value,
            What::Database => self.to.database = value,
            What::Auth => self.to.auth = value,
            What::Authority => self.to.authority = Some(value).filter(|it| !it.is_empty()),
            What::Password => {}
        }
    }

    fn secret(&self, cx: &App) -> Option<Secret> {
        let field = self.fields.get(&What::Password)?.as_ref()?;
        let typed = field.input.read(cx).value();
        (!typed.is_empty()).then(|| Secret::new(typed.to_string()))
    }

    /// What the screen is called while it is open.
    pub fn title(&self, cx: &App) -> String {
        match self.known {
            true => {
                // Without the address that may be on its way there.
                let name = self.to.name.split("://").next().unwrap_or_default();
                said(cx, "database.edit", &[("name", name)])
            }
            false => language::text(cx, "database.new"),
        }
    }

    fn is_file(&self) -> bool {
        self.to.engine == Some(Engine::Sqlite)
    }

    /// A field with what it can't have.
    fn refused(&self, what: What, wrong: Wrong, cx: &App) -> Refused {
        let field = what.label(self.is_file(), cx);
        let values = [("field", field.as_str())];
        let key = match wrong {
            Wrong::Password => "database.form.has_password",
            Wrong::Address => "database.form.has_address",
            Wrong::Colon => "database.form.has_colon",
            Wrong::Host => "database.form.odd_host",
        };
        Refused {
            said: said(cx, key, &values),
            empties: (wrong == Wrong::Password).then_some(what),
        }
    }

    fn say(&mut self, refused: Refused) {
        if let Some(what) = refused.empties {
            self.set(what, String::new());
            // Made again without it.
            self.fields.insert(what, None);
        }
        self.said = Some(refused.said);
    }

    /// What is wrong with it, or the connection as it is saved.
    fn whole(&self, cx: &App) -> Result<Connection, Refused> {
        let mut to = self.to.clone();
        let mut port_said = self.port.clone();
        if to.engine != Some(Engine::Mongo) {
            // No other one asks for it.
            to.auth.clear();
        }
        for text in [
            &mut to.name,
            &mut to.host,
            &mut to.user,
            &mut to.database,
            &mut to.auth,
        ] {
            *text = text.trim().to_string();
        }
        if self.is_file() {
            if to.database.is_empty() {
                return Err(language::text(cx, "database.form.no_file").into());
            }
            (to.host, to.user, to.port) = Default::default();
            to.authority = None;
        } else {
            if to.host.is_empty() {
                return Err(language::text(cx, "database.form.no_host").into());
            }
            if let Some((host, port)) = split_port(&to.host) {
                (port_said, to.host) = (port.to_string(), host.into());
            }
            to.port = match port_said.trim() {
                "" => None,
                port => match port.parse::<u16>() {
                    Ok(port) if port > 0 => Some(port),
                    _ => return Err(language::text(cx, "database.form.bad_port").into()),
                },
            };
            if to.tls != Tls::Verify {
                to.authority = None;
            }
        }
        if let Some((part, wrong)) = misplaced(&to) {
            let what = match part {
                Part::Name => What::Name,
                Part::Host => What::Host,
                Part::User => What::User,
                Part::Database => What::Database,
                Part::Auth => What::Auth,
                Part::Authority => What::Authority,
            };
            return Err(self.refused(what, wrong, cx));
        }
        if to.name.is_empty() {
            let file = ui::split_path(std::path::Path::new(&to.database)).1;
            to.name = match () {
                _ if self.is_file() => file,
                _ if to.database.is_empty() => to.host.clone(),
                _ => to.database.clone(),
            };
        }
        Ok(to)
    }
}

/// The port a server of `engine` listens on when nobody says another.
fn usual_port(engine: Engine) -> &'static str {
    match engine {
        Engine::Postgres => "5432",
        Engine::MySql => "3306",
        Engine::Mongo => "27017",
        Engine::Sqlite => "",
    }
}

/// An id no other connection has.
fn new_id() -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    format!("c-{:x}", now.map_or(0, |now| now.as_nanos()))
}

impl DatabaseView {
    fn form(&mut self) -> Option<&mut Form> {
        match &mut self.shown {
            Shown::Form(form) => Some(form),
            _ => None,
        }
    }

    pub(super) fn new_connection(&mut self, cx: &mut Context<Self>) {
        let to = Connection {
            id: new_id(),
            engine: Some(Engine::Postgres),
            ..Default::default()
        };
        self.shown = Shown::Form(Box::new(Form::new(to, false)));
        self.said = None;
        cx.notify();
    }

    pub(super) fn edit_connection(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(to) = self.connections.iter().find(|one| one.id == id) {
            self.shown = Shown::Form(Box::new(Form::new(to.clone(), true)));
            self.said = None;
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    /// Fill it with an address, whose password goes to its field. What the
    /// address doesn't say stays as it was, and what came of it is said.
    fn fill_form(&mut self, to: Connection, secret: Option<Secret>, cx: &mut Context<Self>) {
        let taken = language::text(cx, "database.form.taken");
        let Some(form) = self.form() else { return };
        // The usual port of another engine is another one.
        if to.port.is_some() || form.to.engine != to.engine {
            form.port = to.port.map(|port| port.to_string()).unwrap_or_default();
        }
        let or = |new: String, old: &mut String| match new.is_empty() {
            true => std::mem::take(old),
            false => new,
        };
        let old = &mut form.to;
        form.to = Connection {
            id: std::mem::take(&mut old.id),
            name: match old.name.trim().is_empty() {
                true => to.name,
                false => std::mem::take(&mut old.name),
            },
            user: or(to.user, &mut old.user),
            database: or(to.database, &mut old.database),
            auth: or(to.auth, &mut old.auth),
            authority: to.authority.or(old.authority.take()),
            ..to
        };
        (form.said, form.problem) = (Some(taken), None);
        self.show_values(secret, cx);
    }

    /// What the form has goes to its fields, that keep the keyboard; and a
    /// password, if there is one, to its own.
    fn show_values(&mut self, secret: Option<Secret>, cx: &mut Context<Self>) {
        cx.notify();
        let Some(form) = self.form() else { return };
        let here = form.fields.values().flatten().next();
        let here = here.map(|field| field.window);
        form.shows = true;
        let this = cx.weak_entity();
        // From where there is no window at hand.
        cx.defer(move |cx| {
            let window = match here {
                Some(here) => cx.windows().into_iter().find(|one| one.window_id() == here),
                None => cx.active_window(),
            };
            let _ = this.update(cx, |this, _| {
                if let Some(form) = this.form() {
                    form.shows = false;
                }
            });
            let Some(window) = window else { return };
            let _ = window.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    for what in What::ALL {
                        let Some(form) = this.form() else { return };
                        let known = form.fields.get(&what).is_some_and(Option::is_some);
                        let value = match (what, &secret) {
                            (What::Password, None) => continue,
                            (What::Password, Some(secret)) => secret.reveal().to_string(),
                            _ if !known => continue,
                            _ => form.value(what).to_string(),
                        };
                        let input = this.form_field(what, window, cx);
                        if input.read(cx).value() != value.as_str() {
                            input.update(cx, |input, cx| input.set_value(value, window, cx));
                        }
                    }
                });
            });
        });
    }

    fn paste_address(&mut self, cx: &mut Context<Self>) {
        if self.form().is_none_or(|form| form.busy.is_some()) {
            return;
        }
        let pasted = cx.read_from_clipboard().and_then(|item| item.text());
        let taken = (self.doors.address)(pasted.unwrap_or_default().trim());
        let none = match taken {
            Ok((to, secret)) => return self.fill_form(to, secret, cx),
            Err(NoAddress::Ambiguous) => language::text(cx, "database.form.ambiguous"),
            Err(NoAddress::Other) => language::text(cx, "database.form.no_address"),
        };
        if let Some(form) = self.form() {
            form.said = Some(none);
        }
        cx.notify();
    }

    fn form_field(
        &mut self,
        what: What,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<InputState> {
        let mut known = None;
        let (mut now, mut hint) = (String::new(), String::new());
        if let Some(form) = self.form() {
            known = form.fields.remove(&what).flatten();
            now = form.value(what).to_string();
            hint = match what {
                What::Port => usual_port(form.to.engine.unwrap_or(Engine::Postgres)).into(),
                _ => hint,
            };
        }
        if what == What::Password && self.form().is_some_and(|form| form.known) {
            hint = language::text(cx, "database.form.password.kept");
        }
        if what == What::Auth {
            hint = language::text(cx, "database.form.auth.hint");
        }
        let typed =
            move |this: &mut Self, value: String, event: &InputEvent, cx: &mut Context<Self>| {
                this.form_typed(what, value, event, cx)
            };
        let secret = what == What::Password;
        let input = Self::field(&mut known, hint.into(), &now, secret, typed, window, cx);
        if let Some(form) = self.form() {
            form.fields.insert(what, known);
        }
        input
    }

    fn form_typed(
        &mut self,
        what: What,
        value: String,
        event: &InputEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                // Enter also changes the field, for the same text it had.
                let Some(form) = self.form().filter(|form| !form.shows) else {
                    return;
                };
                let before = form.value(what).chars().count();
                let password = what != What::Password && has_password(&value);
                (form.said, form.problem) = (None, None);
                if value.contains("://") {
                    // Written by hand it is an address only at its end: it is
                    // waited for. More than a letter at once was pasted.
                    let pasted = value.chars().count() > before + 1;
                    form.set(what, value);
                    if pasted {
                        self.take_address(what, false, cx);
                    }
                } else if password {
                    // It doesn't stay in sight.
                    let refused = form.refused(what, Wrong::Password, cx);
                    form.say(refused);
                } else {
                    form.set(what, value);
                }
                cx.notify();
            }
            InputEvent::Blur => {
                self.settle(what, cx);
            }
            InputEvent::PressEnter { .. } => self.save_form(cx),
            _ => {}
        }
    }

    /// The field is as the user wants it: an address in it goes each part to
    /// its place, and so does a port written with its server. Whether
    /// something changed that he has to look at.
    fn settle(&mut self, what: What, cx: &mut Context<Self>) -> bool {
        let Some(form) = self.form().filter(|form| form.busy.is_none()) else {
            return false;
        };
        if form.value(what).contains("://") {
            return self.take_address(what, true, cx);
        }
        let Some((host, port)) = split_port(&form.to.host).filter(|_| what == What::Host) else {
            return false;
        };
        let (host, port) = (host.to_string(), port.to_string());
        let other = !["", &*port].contains(&form.port.trim());
        let label = What::Port.label(false, cx);
        let values = [("port", port.as_str()), ("field", label.as_str())];
        form.said = Some(said(cx, "database.form.port_moved", &values));
        (form.to.host, form.port) = (host, port);
        self.show_values(None, cx);
        other
    }

    /// Takes apart the address in `what`, if it is whole. One that isn't
    /// stays there, and at its `end` it is said.
    fn take_address(&mut self, what: What, end: bool, cx: &mut Context<Self>) -> bool {
        let address = self.doors.address.clone();
        let Some(form) = self.form() else {
            return false;
        };
        let value = form.value(what).to_string();
        let mut refused = match address(value.trim()) {
            Ok((to, secret)) if !to.host.is_empty() || to.engine == Some(Engine::Sqlite) => {
                form.set(what, String::new());
                self.fill_form(to, secret, cx);
                return true;
            }
            Err(NoAddress::Ambiguous) => {
                // A piece of it may be the password.
                let emptied = form.refused(what, Wrong::Password, cx);
                let why = language::text(cx, "database.form.ambiguous");
                Refused {
                    said: format!("{why} {}", emptied.said),
                    ..emptied
                }
            }
            _ if has_password(&value) => form.refused(what, Wrong::Password, cx),
            _ if end => form.refused(what, Wrong::Address, cx),
            _ => return false,
        };
        // The field empties where it is, with the keyboard in it.
        if let Some(what) = refused.empties.take() {
            form.set(what, String::new());
        }
        form.say(refused);
        self.show_values(None, cx);
        true
    }

    /// Whether some field had to be put right first: it isn't saved nor tried
    /// before the user sees it.
    fn settles(&mut self, cx: &mut Context<Self>) -> bool {
        What::ALL.into_iter().any(|what| self.settle(what, cx))
    }

    /// Enter with it and leave: nothing is saved.
    fn try_form(&mut self, cx: &mut Context<Self>) {
        if self.settles(cx) {
            return;
        }
        let doors = self.doors.clone();
        let Some(form) = self.form() else { return };
        if form.busy.is_some() {
            return;
        }
        (form.said, form.problem) = (None, None);
        let to = match form.whole(cx) {
            Ok(to) => to,
            Err(refused) => {
                form.say(refused);
                return cx.notify();
            }
        };
        let (typed, known) = (form.secret(cx), form.known);
        let id = to.id.clone();
        let tried = cx
            .background_executor()
            .spawn(async move { doors.enter(&to, typed, known).map(drop) });
        let task = cx.spawn(async move |this, cx| {
            let tried = tried.await;
            let _ = this.update(cx, |this, cx| {
                let works = language::text(cx, "database.form.works");
                if let Some(form) = this.form().filter(|form| form.to.id == id) {
                    form.busy = None;
                    match tried {
                        Ok(()) => form.said = Some(works),
                        Err(problem) => form.problem = Some(problem),
                    }
                }
                cx.notify();
            });
        });
        form.busy = Some((true, task));
        cx.notify();
    }

    /// Keep it: its password in the keychain, the rest in the app's folder.
    /// The system may ask about the first, for long: if the user leaves the
    /// form meanwhile, neither is kept.
    fn save_form(&mut self, cx: &mut Context<Self>) {
        if self.settles(cx) {
            return;
        }
        let (doors, data) = (self.doors.clone(), self.data.clone());
        let Some(form) = self.form() else { return };
        if form.busy.is_some() {
            return;
        }
        (form.said, form.problem) = (None, None);
        let to = match form.whole(cx) {
            Ok(to) => to,
            Err(refused) => {
                form.say(refused);
                return cx.notify();
            }
        };
        let secret = form.secret(cx).filter(|_| !form.is_file());
        let here = Arc::downgrade(&form.here);
        form.busy = Some((false, Task::ready(())));
        let (keep, id) = (doors.keep.clone(), to.id.clone());
        let keeping = secret.map(|secret| {
            cx.background_executor()
                .spawn(async move { keep(&id, &secret) })
        });
        let background = cx.background_executor().clone();
        // It goes on without the form, or nobody would undo what it did.
        cx.spawn(async move |this, cx| {
            let kept = match keeping {
                Some(keeping) => Some(keeping.await),
                None => None,
            };
            if here.upgrade().is_none() {
                if let Some(Ok(())) = kept {
                    let forget = async move { (doors.forget)(&to.id) };
                    let _ = background.spawn(forget).await;
                }
                return;
            }
            let own = to.clone();
            let save = async move { data.map_or(Ok(()), |it| store::save_connection(&it, &own)) };
            let saved = background.spawn(save).await;
            let _ = this.update(cx, |this, cx| {
                let shown = here.upgrade().is_some();
                this.was_saved(to, kept.unwrap_or(Ok(())), saved, shown, cx)
            });
        })
        .detach();
        cx.notify();
    }

    fn was_saved(
        &mut self,
        to: Connection,
        kept: Result<(), DbProblem>,
        saved: std::io::Result<()>,
        shown: bool,
        cx: &mut Context<Self>,
    ) {
        if let Err(err) = saved {
            let why = said(cx, "database.not_saved", &[("why", &err.to_string())]);
            if let Some(form) = self.form().filter(|_| shown) {
                (form.busy, form.said) = (None, Some(why));
            }
            return cx.notify();
        }
        let id = to.id.clone();
        let place = |one: &Connection| {
            let who = (one.user.clone(), one.auth.clone());
            let there = (one.host.clone(), one.port, one.srv, one.database.clone());
            (one.engine, there, who)
        };
        let mut elsewhere = true;
        match self.connections.iter_mut().find(|one| one.id == id) {
            Some(one) => {
                elsewhere = place(one) != place(&to);
                *one = to;
            }
            None => self.connections.push(to),
        }
        if let Some(open) = self.open.get_mut(&id) {
            open.leave(State::Off);
            // What was read of the other place isn't of this one.
            let windows = elsewhere.then(|| open.elsewhere());
            for window in windows.into_iter().flatten() {
                table_viewer::close_window(window, cx);
            }
        }
        self.said = kept
            .is_err()
            .then(|| language::text(cx, "database.password.not_kept"));
        // He may have gone elsewhere while it was written.
        if shown {
            self.show_connection(&id, cx);
        }
        cx.notify();
    }

    /// Choose a file for `what`.
    fn choose_file(&mut self, what: What, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(form) = this.form() {
                    form.set(what, path.display().to_string());
                    // Made again with it.
                    form.fields.remove(&what);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_field(
        &mut self,
        what: What,
        label: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let input = self.form_field(what, window, cx);
        v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(div().text_xs().text_color(ui::muted()).child(label.clone()))
            .child(
                ui::field()
                    .debug_selector(move || format!("database-field-{}", what.id()))
                    .w_full()
                    .min_w_0()
                    .child(
                        Input::new(&input)
                            .appearance(false)
                            .small()
                            .aria_label(label),
                    ),
            )
    }

    pub(super) fn render_form(
        &mut self,
        fit: Fit,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let Some(form) = self.form() else {
            return div().into_any_element();
        };
        let engine = form.to.engine.unwrap_or(Engine::Postgres);
        let (is_file, tls) = (form.is_file(), form.to.tls);
        let busy = form.busy.as_ref().map(|(trying, _)| *trying);
        let (told, problem) = (form.said.clone(), form.problem.clone());
        let more = problem.as_ref();
        let more = more.and_then(|problem| refused_said(problem, &form.to, cx));
        let text = |key: &'static str, cx: &App| language::text(cx, key);

        let engines = ENGINES.map(|(one, id)| {
            action(id, None, engine_name(one).into())
                .selected(one == engine)
                .muted(one != engine)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(form) = this.form() {
                        form.to.engine = Some(one);
                        (form.said, form.problem) = (None, None);
                        // Its usual port is another one.
                        form.fields.remove(&What::Port);
                    }
                    cx.notify();
                }))
        });
        let engines = h_flex()
            .id("database-engines")
            .role(Role::Group)
            .aria_label(language::text(cx, "database.form.engine"))
            .flex_wrap()
            .gap_1()
            .children(engines);

        let mut rows: Vec<Div> = Vec::new();
        let pair = |first: Div, second: Div| {
            let pair = div().flex().gap_3().w_full().min_w_0();
            match fit.narrow {
                true => pair.flex_col().child(first).child(second),
                false => pair.flex_row().child(first).child(second),
            }
        };
        let name = language::text(cx, "database.form.name");
        rows.push(self.render_field(What::Name, name, window, cx));
        if is_file {
            let label = text("database.form.file", cx);
            let choose = text("database.form.choose", cx);
            rows.push(
                h_flex()
                    .items_end()
                    .gap_2()
                    .child(self.render_field(What::Database, label, window, cx))
                    .child(
                        action("database-file", Some(IconName::FolderOpen), choose).on_click(
                            cx.listener(|this, _, _, cx| this.choose_file(What::Database, cx)),
                        ),
                    ),
            );
        } else {
            let label = text("database.form.host", cx);
            let host = self.render_field(What::Host, label, window, cx);
            let label = text("database.form.port", cx);
            let port = self.render_field(What::Port, label, window, cx);
            let port = match fit.narrow {
                true => port,
                false => port.flex_none().w(rems(120. / 16.)),
            };
            rows.push(pair(host, port));
            let label = text("database.form.user", cx);
            let user = self.render_field(What::User, label, window, cx);
            let label = text("database.form.password", cx);
            let password = self.render_field(What::Password, label, window, cx);
            rows.push(pair(user, password));
            let label = text("database.form.database", cx);
            let database = self.render_field(What::Database, label, window, cx);
            rows.push(match engine {
                Engine::Mongo => {
                    let label = text("database.form.auth", cx);
                    pair(database, self.render_field(What::Auth, label, window, cx))
                }
                _ => database,
            });
            rows.push(self.render_tls(tls, cx));
            if tls == Tls::Verify {
                let label = text("database.form.authority", cx);
                let choose = text("database.form.choose", cx);
                rows.push(
                    h_flex()
                        .items_end()
                        .gap_2()
                        .child(self.render_field(What::Authority, label, window, cx))
                        .child(
                            action("database-authority", Some(IconName::FolderOpen), choose)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.choose_file(What::Authority, cx)
                                })),
                        ),
                );
            }
        }
        let note = match is_file {
            true => text("database.form.file.note", cx),
            false => text("database.form.password.note", cx),
        };
        let paste = action(
            "database-paste",
            Some(IconName::ClipboardPaste),
            text("database.form.paste", cx),
        )
        .on_click(cx.listener(|this, _, _, cx| this.paste_address(cx)));
        let told = told.map(|told| {
            div()
                .id("database-form-said")
                .debug_selector(|| "database-form-said".into())
                .role(Role::Status)
                .aria_label(told.clone())
                .text_size(rems(13. / 16.))
                .child(told)
        });
        let problem = problem.map(|problem| problem_card(&problem, more, cx));
        let body = div().flex_1().min_h_0().child(
            div().size_full().scroll_y().child(
                v_flex()
                    .w_full()
                    .max_w(rems(640. / 16.))
                    .mx_auto()
                    .p(rems(if fit.narrow { 12. } else { 20. } / 16.))
                    .gap_3()
                    .child(engines)
                    .when(!is_file, |d| d.child(h_flex().child(paste)))
                    .children(rows)
                    .child(div().text_xs().text_color(ui::muted()).child(note))
                    .children(told)
                    .children(problem),
            ),
        );
        let foot = h_flex()
            .flex_none()
            .flex_wrap()
            .justify_end()
            .gap_2()
            .px(rems(if fit.narrow { 12. } else { 16. } / 16.))
            .py_2()
            .border_t_1()
            .border_color(ui::border())
            .child(
                action("database-form-cancel", None, text("database.cancel", cx))
                    .ghost()
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.shown = match this.connection() {
                            Some(_) => Shown::Work,
                            None => Shown::List,
                        };
                        window.focus(&this.focus, cx);
                        cx.notify();
                    })),
            )
            .child(
                action("database-try", None, text("database.form.try", cx))
                    .loading(busy == Some(true))
                    .disabled(busy == Some(false))
                    .on_click(cx.listener(|this, _, _, cx| this.try_form(cx))),
            )
            .child(
                action("database-save", None, text("database.form.save", cx))
                    .primary()
                    .loading(busy == Some(false))
                    .on_click(cx.listener(|this, _, _, cx| this.save_form(cx))),
            );
        v_flex()
            .size_full()
            .child(body)
            .child(foot)
            .into_any_element()
    }

    fn render_tls(&self, now: Tls, cx: &mut Context<Self>) -> Div {
        let options = [
            (Tls::Off, "database-tls-off", "database.tls.off"),
            (Tls::Require, "database-tls-require", "database.tls.require"),
            (Tls::Verify, "database-tls-verify", "database.tls.verify"),
        ];
        let note = match now {
            Tls::Off => language::text(cx, "database.tls.off.note"),
            Tls::Require => language::text(cx, "database.tls.require.note"),
            Tls::Verify => language::text(cx, "database.tls.verify.note"),
        };
        let options = options.map(|(one, id, key)| {
            action(id, None, language::text(cx, key))
                .selected(one == now)
                .muted(one != now)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(form) = this.form() {
                        form.to.tls = one;
                        (form.said, form.problem) = (None, None);
                    }
                    cx.notify();
                }))
        });
        let label = language::text(cx, "database.form.tls");
        v_flex()
            .gap_1()
            .child(div().text_xs().text_color(ui::muted()).child(label.clone()))
            .child(
                h_flex()
                    .id("database-tls")
                    .role(Role::Group)
                    .aria_label(label)
                    .flex_wrap()
                    .gap_1()
                    .children(options),
            )
            .child(div().text_xs().text_color(ui::muted()).child(note))
    }
}
