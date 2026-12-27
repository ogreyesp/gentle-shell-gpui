//! The reasons of `gentle_core::project_inventory::reasons` in the
//! interface's language, put in words each time they are drawn.

use gentle_core::project_inventory::reasons::{Cause, Field, Problem, Refusal, ServerProblem};
use gpui_kit::App;

use crate::shared::language;

pub(super) fn cause_key(cause: Cause) -> &'static str {
    match cause {
        Cause::Denied => "project.cause.denied",
        Cause::Full => "project.cause.full",
        Cause::InUse => "project.cause.in_use",
        Cause::Other => "project.cause.other",
    }
}

fn problem_key(problem: &Problem) -> &'static str {
    match problem {
        Problem::NotJson(_) => "project.problem.not_json",
        Problem::Unreadable(..) => "project.problem.unreadable",
        Problem::NoDescription => "project.problem.no_description",
        Problem::BadHeader => "project.problem.bad_header",
        Problem::NotInstalled => "project.problem.not_installed",
        Problem::Server(problem) => match problem {
            ServerProblem::OnlyChanges => "project.problem.server.only_changes",
            ServerProblem::NameTaken(_) => "project.problem.server.name_taken",
            ServerProblem::ProjectAuth => "project.problem.server.project_auth",
            ServerProblem::BadName => "project.problem.server.bad_name",
            ServerProblem::NotObject => "project.problem.server.not_object",
            ServerProblem::Sse => "project.problem.server.sse",
            ServerProblem::NoConnection => "project.problem.server.no_connection",
            ServerProblem::Field(field) => match field {
                Field::Enabled => "project.problem.server.enabled",
                Field::Description => "project.problem.server.description",
                Field::Timeout => "project.problem.server.timeout",
                Field::Url => "project.problem.server.url",
                Field::Headers => "project.problem.server.headers",
                Field::Args => "project.problem.server.args",
                Field::Env => "project.problem.server.env",
                Field::Cwd => "project.problem.server.cwd",
            },
        },
    }
}

fn refusal_key(refusal: &Refusal) -> &'static str {
    match refusal {
        Refusal::NotJson(_) => "project.refusal.not_json",
        Refusal::Unreadable(..) => "project.refusal.unreadable",
        Refusal::Unexpected { .. } => "project.refusal.unexpected",
        Refusal::Unknown(_) => "project.refusal.unknown",
        Refusal::Gone => "project.refusal.gone",
        Refusal::Untrusted => "project.refusal.untrusted",
        Refusal::BuiltIn => "project.refusal.built_in",
        Refusal::Overruled(_) => "project.refusal.overruled",
        Refusal::OnlyTrusted(_) => "project.refusal.only_trusted",
        Refusal::Changed(_) => "project.refusal.changed",
        Refusal::Unwritable(..) => "project.refusal.unwritable",
        Refusal::NotPutBack { .. } => "project.refusal.not_put_back",
    }
}

/// Why an item isn't loaded.
pub(in crate::features::project) fn problem(problem: &Problem, cx: &App) -> String {
    let text = language::text(cx, problem_key(problem));
    match problem {
        Problem::NotJson(file) => text.replace("{file}", file),
        Problem::Unreadable(file, cause) => text
            .replace("{cause}", &language::text(cx, cause_key(*cause)))
            .replace("{file}", file),
        Problem::Server(ServerProblem::NameTaken(name)) => text.replace("{name}", name),
        Problem::NoDescription
        | Problem::BadHeader
        | Problem::NotInstalled
        | Problem::Server(_) => text,
    }
}

/// Why nothing was applied.
pub(in crate::features::project) fn refusal(why: &Refusal, cx: &App) -> String {
    let text = language::text(cx, refusal_key(why));
    let caused =
        |text: String, cause: Cause| text.replace("{cause}", &language::text(cx, cause_key(cause)));
    match why {
        Refusal::NotJson(file) | Refusal::Unknown(file) | Refusal::Changed(file) => {
            text.replace("{file}", file)
        }
        Refusal::Unreadable(file, cause) | Refusal::Unwritable(file, cause) => {
            caused(text, *cause).replace("{file}", file)
        }
        Refusal::Unexpected { file, key } => text.replace("{key}", key).replace("{file}", file),
        Refusal::NotPutBack { file, cause, left } => caused(text, *cause)
            .replace("{file}", file)
            .replace("{left}", &left.join(", ")),
        Refusal::Overruled(name) => text.replace("{name}", name),
        Refusal::OnlyTrusted(why) => text.replace("{why}", &refusal(why, cx)),
        Refusal::Gone | Refusal::Untrusted | Refusal::BuiltIn => text,
    }
}
