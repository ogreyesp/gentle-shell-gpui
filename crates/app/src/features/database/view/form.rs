//! A connection's form: what each engine asks for, an address pasted in its
//! place, and trying it. The password goes from its field to the keychain
//! and nowhere else: what is mirrored of the fields leaves it out.

use gentle_core::db::model::Tls;
use gentle_core::db::places::{Part, Wrong, has_password, misplaced};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::Input;
use gpui_kit::component::{Selectable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;

use super::render::{Fit, action};
use super::words::{engine_name, problem_card};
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
    Authority,
}

impl What {
    fn id(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Host => "host",
            Self::Port => "port",
            Self::User => "user",
            Self::Password => "password",
            Self::Database => "database",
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
        }
    }

    fn value(&self, what: What) -> &str {
        match what {
            What::Name => &self.to.name,
            What::Host => &self.to.host,
            What::Port => &self.port,
            What::User => &self.to.user,
            What::Database => &self.to.database,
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
            true => said(cx, "database.edit", &[("name", &self.to.name)]),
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
        for text in [&mut to.name, &mut to.host, &mut to.user, &mut to.database] {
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
            to.port = match self.port.trim() {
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
                Part::Database | Part::Auth => What::Database,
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

    /// Fill it with an address, whose password goes to its field.
    fn fill_form(
        &mut self,
        to: Connection,
        secret: Option<Secret>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = self.form() else { return };
        let (id, name) = (form.to.id.clone(), form.to.name.clone());
        let own = Connection {
            id,
            name: if name.is_empty() {
                to.name.clone()
            } else {
                name
            },
            ..to
        };
        *form = Form::new(own, form.known);
        if let Some(secret) = secret {
            let input = self.form_field(What::Password, window, cx);
            input.update(cx, |input, cx| {
                input.set_value(secret.reveal().to_string(), window, cx)
            });
        }
        cx.notify();
    }

    fn paste_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pasted = cx.read_from_clipboard().and_then(|item| item.text());
        let taken = (self.doors.address)(pasted.unwrap_or_default().trim());
        let none = match taken {
            Ok((to, secret)) => return self.fill_form(to, secret, window, cx),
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
                // A password, by itself or in a whole address, doesn't stay
                // in sight in any other field.
                let open = what != What::Password;
                let has = open && has_password(&value);
                let address = value.contains("://") && (has || what == What::Host);
                let taken = match address {
                    true => (self.doors.address)(value.trim()),
                    false => Err(NoAddress::Other),
                };
                if taken.as_ref().err() != Some(&NoAddress::Other) {
                    let said = language::text(cx, "database.form.ambiguous");
                    let empties = Some(what);
                    if let Some(form) = self.form() {
                        form.say(Refused { said, empties });
                    }
                    return match taken {
                        // What it says then is the form's, filled again.
                        Ok((to, secret)) => self.fill_later(to, secret, cx),
                        Err(_) => cx.notify(),
                    };
                }
                // An address may still be on its way in the server's.
                if has && !(address && what == What::Host) {
                    if let Some(form) = self.form() {
                        let refused = form.refused(what, Wrong::Password, cx);
                        form.say(refused);
                    }
                    return cx.notify();
                }
                if let Some(form) = self.form() {
                    form.set(what, value);
                    (form.said, form.problem) = (None, None);
                }
                cx.notify();
            }
            InputEvent::PressEnter { .. } => self.save_form(cx),
            _ => {}
        }
    }

    /// [`Self::fill_form`] from where there is no window at hand.
    fn fill_later(&mut self, to: Connection, secret: Option<Secret>, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        cx.defer(move |cx| {
            let Some(window) = cx.active_window() else {
                return;
            };
            let _ = window.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| this.fill_form(to, secret, window, cx));
            });
        });
        cx.notify();
    }

    /// Enter with it and leave: nothing is saved.
    fn try_form(&mut self, cx: &mut Context<Self>) {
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
        let tried = cx.background_executor().spawn(async move {
            let kept = || match known {
                true => (doors.read)(&to.id).ok().flatten(),
                false => None,
            };
            let secret = typed.or_else(kept);
            (doors.connect)(&to, secret.as_ref()).map(drop)
        });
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
    fn save_form(&mut self, cx: &mut Context<Self>) {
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
        let saving = {
            let to = to.clone();
            cx.background_executor().spawn(async move {
                let kept = secret.map_or(Ok(()), |secret| (doors.keep)(&to.id, &secret));
                let saved = data.map_or(Ok(()), |data| store::save_connection(&data, &to));
                (kept, saved)
            })
        };
        let task = cx.spawn(async move |this, cx| {
            let (kept, saved) = saving.await;
            let _ = this.update(cx, |this, cx| this.was_saved(to, kept, saved, cx));
        });
        form.busy = Some((false, task));
        cx.notify();
    }

    fn was_saved(
        &mut self,
        to: Connection,
        kept: Result<(), DbProblem>,
        saved: std::io::Result<()>,
        cx: &mut Context<Self>,
    ) {
        if let Err(err) = saved {
            let why = said(cx, "database.not_saved", &[("why", &err.to_string())]);
            if let Some(form) = self.form() {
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
        self.show_connection(&id, cx);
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
            rows.push(self.render_field(What::Database, label, window, cx));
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
        .on_click(cx.listener(|this, _, window, cx| this.paste_address(window, cx)));
        let told = told.map(|told| {
            div()
                .id("database-form-said")
                .debug_selector(|| "database-form-said".into())
                .role(Role::Status)
                .aria_label(told.clone())
                .text_size(rems(13. / 16.))
                .child(told)
        });
        let problem = problem.map(|problem| problem_card(&problem, None, cx));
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
