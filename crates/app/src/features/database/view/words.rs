//! What the screen says of an engine, a connection and what went wrong.

use gentle_core::db::model::{Connection, DbProblem, Engine, TableKind};
use gentle_core::table_ask::{self, Figures};
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Sizable as _, h_flex, v_flex};

use super::*;
use crate::shared::ui::ScrollArea as _;

/// A brand is the same in every language.
pub fn engine_name(engine: Engine) -> &'static str {
    match engine {
        Engine::Postgres => "PostgreSQL",
        Engine::MySql => "MySQL / MariaDB",
        Engine::Sqlite => "SQLite",
        Engine::Mongo => "MongoDB",
    }
}

/// Where it goes: the file, or the database and its server.
pub fn place_of(connection: &Connection, cx: &App) -> String {
    let database = connection.database.trim();
    if connection.engine == Some(Engine::Sqlite) {
        let (folder, name) = ui::split_path(std::path::Path::new(database));
        return format!("{folder}{name}");
    }
    if database.is_empty() {
        return connection.host.clone();
    }
    let values = [("database", database), ("host", connection.host.as_str())];
    said(cx, "database.place", &values)
}

pub fn kind_name(kind: TableKind, cx: &App) -> String {
    match kind {
        TableKind::Table => language::text(cx, "database.kind.table"),
        TableKind::View => language::text(cx, "database.kind.view"),
        TableKind::Collection => language::text(cx, "database.kind.collection"),
    }
}

pub fn kind_icon(kind: TableKind) -> IconName {
    match kind {
        TableKind::Table => IconName::Table,
        TableKind::View => IconName::Eye,
        TableKind::Collection => IconName::Braces,
    }
}

pub fn figures(cx: &App) -> Figures {
    Figures::new(&|key| language::text(cx, key))
}

pub fn rows_said(n: u64, cx: &App) -> String {
    table_ask::rows_said(n, &|key| language::text(cx, key))
}

/// What the database guesses: never an exact figure.
pub fn about_rows(n: u64, cx: &App) -> String {
    if n < 2 {
        return rows_said(n, cx);
    }
    said(cx, "database.about_rows", &[("rows", &rows_said(n, cx))])
}

/// How long it took: "340 ms", "1,2 s", "3 min 05 s".
pub fn time_said(took: Duration, cx: &App) -> String {
    let millis = took.as_millis();
    if millis < 1_000 {
        return format!("{millis}\u{a0}ms");
    }
    if millis < 60_000 {
        let point = language::text(cx, "tables.decimal");
        let seconds = format!("{:.1}", took.as_secs_f64());
        return format!("{}\u{a0}s", seconds.replace('.', &point));
    }
    let seconds = took.as_secs();
    format!("{}\u{a0}min {:02}\u{a0}s", seconds / 60, seconds % 60)
}

/// What went wrong in the app's words, and the server's own to go with them.
pub fn problem_said(problem: &DbProblem, cx: &App) -> (String, Option<String>) {
    let (key, below) = match problem {
        DbProblem::Unreachable(own) => ("database.problem.unreachable", own),
        DbProblem::Refused(own) => ("database.problem.refused", own),
        DbProblem::Tls(own) => ("database.problem.tls", own),
        DbProblem::NotReading(own) => ("database.problem.not_reading", own),
        DbProblem::Console(as_query) => ("database.problem.console", as_query),
        DbProblem::Json { so, .. } => ("database.problem.json", so),
        DbProblem::Query { said, .. } => ("database.problem.query", said),
        DbProblem::Cancelled => return (language::text(cx, "database.problem.cancelled"), None),
        DbProblem::Lost(own) => ("database.problem.lost", own),
        DbProblem::NoSecret(own) if own.is_empty() => ("database.problem.no_password", own),
        DbProblem::NoSecret(own) => ("database.problem.no_secret", own),
        DbProblem::Other(own) => ("database.problem.other", own),
    };
    let below = Some(below.trim().to_string()).filter(|own| !own.is_empty());
    (language::text(cx, key), below)
}

/// What else may be wrong when `to` says that the user isn't good: MongoDB
/// looks for him in one database, and says no more than that.
pub fn refused_said(problem: &DbProblem, to: &Connection, cx: &App) -> Option<String> {
    let refused = matches!(problem, DbProblem::Refused(_)) && to.engine == Some(Engine::Mongo);
    let unsaid = to.auth.trim().is_empty() && !to.user.trim().is_empty();
    (refused && unsaid).then(|| language::text(cx, "database.problem.refused.auth"))
}

/// Both in a line.
pub fn said_whole(problem: &DbProblem, cx: &App) -> String {
    let (own, below) = problem_said(problem, cx);
    [Some(own), below]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ")
}

/// A problem as it is drawn: the app's words, the server's below, and `more`
/// between them, such as where in the text it is.
pub fn problem_card(problem: &DbProblem, more: Option<String>, cx: &App) -> Stateful<Div> {
    let (own, below) = problem_said(problem, cx);
    let whole = [Some(own.clone()), more.clone(), below.clone()];
    let whole: Vec<String> = whole.into_iter().flatten().collect();
    v_flex()
        .id("database-problem")
        .debug_selector(|| "database-problem".into())
        .role(Role::Alert)
        .aria_label(whole.join(" "))
        .flex_none()
        .w_full()
        .min_w_0()
        .gap_2()
        .px_3()
        .py_2()
        .rounded_lg()
        .bg(ui::well())
        .border_1()
        .border_color(ui::danger().opacity(0.35))
        .text_size(rems(13. / 16.))
        .child(
            h_flex()
                .items_start()
                .gap_2()
                .child(
                    Icon::new(IconName::CircleAlert)
                        .small()
                        .text_color(ui::danger()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(own)
                        .children(more.map(|more| div().text_color(ui::muted()).child(more))),
                ),
        )
        .children(below.map(|below| {
            div()
                .min_w_0()
                .max_h(rems(120. / 16.))
                .scroll_y()
                .font_family(ui::mono())
                .text_size(ui::code_rems(12.))
                .text_color(ui::muted())
                .child(below)
        }))
}
