//! The library of the project (`features/artifacts`), from a conversation:
//! what the user keeps of it, by pinning it or with its button, goes there,
//! and what was kept follows the agent. The files are written in the
//! background, never here; the notices are this tab's.

use std::time::Duration;

use gentle_core::artifacts::{self, Artifact, MAX_BYTES};
use gentle_core::attachments::human_size;
use gentle_core::genui::Snapshot;
use gentle_core::tabular::Plain;
use gpui_kit::component::notification::Notification;
use gpui_kit::*;

use super::SessionView;
use crate::features::artifacts::store::{self, Done, Origin, Outcome, Refusal};
use crate::features::genui::{self, Surface, TODO_BOARD, TODO_SURFACE};
use crate::shared::language;

/// How long the agent's versions wait for others: they are written once for
/// a burst of them.
const GATHER: Duration = Duration::from_millis(300);

impl SessionView {
    /// Say in which file the conversation is, before its surfaces are read.
    pub(super) fn place_library(&mut self, session: Option<&std::path::Path>) {
        self.genui.kept.place(session);
    }

    /// Have what is due written and looked for. With nothing kept nothing is.
    pub(super) fn sync_library(&mut self, cx: &mut Context<Self>) {
        if !self.genui.kept.is_due() {
            return;
        }
        let Some(data) = store::data_dir(cx) else {
            return;
        };
        self.look_in_library(data.clone(), cx);
        self.bring_pinned(cx);
        if let Some(from) = self.library_origin(cx) {
            self.genui.kept.write_moved(&from);
        }
        self.write_library(data, cx);
    }

    /// The library is another now: what was taken out isn't here any more.
    pub(super) fn library_changed(&mut self, cx: &mut Context<Self>) {
        self.genui.kept.look_again();
        self.sync_library(cx);
    }

    /// The user changed something in the library: what is of the surfaces here
    /// is taken.
    pub(super) fn take_left(&mut self, cx: &mut Context<Self>) {
        let lost = self.genui.take_left(cx);
        self.say_lost(lost, cx);
        self.keep_edits(cx);
    }

    /// Part of what was done in the library can't be done on `lost` any more.
    fn say_lost(&mut self, lost: Vec<String>, cx: &mut Context<Self>) {
        for name in lost {
            let text = language::text(cx, "genui.saved.dropped").replace("{name}", &name);
            self.toast(Notification::warning(text), cx);
        }
    }

    fn look_in_library(&mut self, data: std::path::PathBuf, cx: &mut Context<Self>) {
        let ids: Vec<String> = self.genui.ids().cloned().collect();
        let Some(from) = self.library_origin(cx) else {
            return;
        };
        let Some(look) = self.genui.kept.look(ids.iter(), from) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move { look.run(&data) });
            let found = found.await;
            let _ = this.update(cx, |this, cx| {
                if !this.genui.kept.looked(found) {
                    return;
                }
                // Those that came to the conversation during the look.
                let ids: Vec<String> = this.genui.ids().cloned().collect();
                ids.iter().for_each(|id| this.genui.kept.meet(id));
                // The agent may have gone on since the record was written.
                if !this.history.is_detached() {
                    let kept = &this.genui.kept;
                    let now = genui::latest(&this.transcript.items, |id| kept.follows(id));
                    now.values().for_each(|seen| this.genui.kept.follow(seen));
                }
                let lost = this.genui.take_found(cx);
                this.say_lost(lost, cx);
                this.keep_edits(cx);
                this.library_told(cx);
                this.sync_library(cx);
            });
        })
        .detach();
    }

    /// Those pinned before there was a library, which waited for their
    /// conversation to be read here.
    fn bring_pinned(&mut self, cx: &mut Context<Self>) {
        let here = |id: &&String| self.genui.surface(id).is_some();
        let waiting = self.genui.kept.waiting().iter();
        let ids: Vec<String> = waiting.filter(here).cloned().collect();
        if ids.is_empty() {
            return;
        }
        for (_, seen) in genui::latest(&self.transcript.items, |id| ids.iter().any(|it| it == id)) {
            let artifact = self.artifact(seen, cx);
            self.genui.kept.bring(artifact);
        }
        self.library_told(cx);
    }

    /// `surface`, as the agent last wrote it, goes in the library; `pinned`,
    /// because it was pinned.
    pub(super) fn keep_surface(&mut self, surface: &Surface, pinned: bool, cx: &mut Context<Self>) {
        let id = surface.id(cx);
        // The app's own list of tasks is the agent's, live.
        if [TODO_SURFACE, TODO_BOARD].contains(&id.as_str()) {
            return;
        }
        let of_items = |items| genui::latest(items, |other| other == id).remove(&id);
        let live = self.history.live().unwrap_or(&self.transcript);
        let seen = of_items(&live.items).or_else(|| of_items(&self.transcript.items));
        let seen = seen.unwrap_or_else(|| surface.written(cx));
        let name = surface.title(cx);
        self.keep_seen(seen, name, pinned, cx);
    }

    /// The Mermaid diagram `id` of an answer goes in the library.
    pub(super) fn keep_diagram(&mut self, id: String, source: &str, cx: &mut Context<Self>) {
        let title = genui::mermaid_title(source, cx);
        self.keep_content(id, artifacts::MERMAID, title, source.into(), cx);
    }

    /// The table `table` of an answer goes in the library.
    pub(super) fn keep_table(&mut self, table: &Plain, cx: &mut Context<Self>) {
        let csv = table.to_csv();
        let mut title = artifacts::table_title(&table.columns);
        if title.is_empty() {
            title = language::text(cx, "tables.conversation");
        }
        self.keep_content(
            artifacts::table_id(&csv),
            artifacts::TABLE,
            title,
            csv.into(),
            cx,
        );
    }

    fn keep_content(
        &mut self,
        id: String,
        kind: &str,
        title: String,
        spec: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        let seen = Snapshot {
            id,
            version: 0,
            kind: kind.into(),
            title: title.clone(),
            spec,
            closed: false,
        };
        self.keep_seen(seen, title, false, cx);
    }

    /// `seen` goes in the library, called `name` in what is said of it.
    fn keep_seen(&mut self, seen: Snapshot, name: String, pinned: bool, cx: &mut Context<Self>) {
        let id = seen.id.clone();
        let say = |key| language::text(cx, key).replacen("{}", &name, 1);
        let waits = self.genui.kept.session().is_none();
        let there = self.genui.kept.has(&id);
        if there && waits {
            if !pinned {
                let note = Notification::info(say("genui.library.waiting"));
                self.note_of(&id, note, cx);
            }
            return;
        }
        let Some(data) = store::data_dir(cx) else {
            if !pinned {
                let why = language::text(cx, "genui.library.no_folder");
                let failed = say("genui.library.failed").replacen("{}", &why, 1);
                self.note_of(&id, Notification::warning(failed), cx);
            }
            return;
        };
        if waits && !pinned {
            let note = Notification::info(say("genui.library.waiting"));
            self.note_of(&id, note, cx);
        }
        let artifact = self.artifact(seen, cx);
        if there {
            self.genui.kept.keep_here(artifact, pinned);
        } else {
            self.genui.kept.take(artifact);
            self.library_told(cx);
        }
        self.write_library(data, cx);
    }

    /// The project whose library has what this conversation keeps. A session
    /// of this computer's server says its own folder; one of another machine
    /// is of the project its tab is in.
    fn library_folder(&self, cx: &App) -> std::path::PathBuf {
        let here = |at: &&crate::features::remote::SessionRef| {
            at.machine == gentle_core::remote_machines::THIS_MACHINE
        };
        let served = self.remote.as_ref().filter(here);
        let served = served.and_then(|at| crate::features::remote::session_cwd(at, cx));
        served.unwrap_or_else(|| self.cwd.clone())
    }

    /// The conversation shown, as its records say it; none until it has a
    /// file.
    fn library_origin(&self, cx: &App) -> Option<Origin> {
        Some(Origin {
            session: self.genui.kept.session()?.to_path_buf(),
            machine: self.library_machine(),
            folder: self.library_folder(cx),
            title: self.named_title().unwrap_or_default(),
        })
    }

    fn library_machine(&self) -> Option<artifacts::Machine> {
        let at = self.remote.as_ref();
        let at = at.filter(|at| at.machine != gentle_core::remote_machines::THIS_MACHINE)?;
        Some(artifacts::Machine {
            key: at.machine.clone(),
            name: at.machine_name.clone(),
        })
    }

    /// The record of `seen`, new.
    fn artifact(&self, seen: Snapshot, cx: &App) -> Artifact {
        let now = store::now();
        Artifact {
            schema: artifacts::SCHEMA,
            id: seen.id,
            kind: seen.kind,
            title: seen.title,
            version: seen.version,
            spec: seen.spec,
            edits: None,
            folder: self.library_folder(cx),
            session: self.genui.kept.session().map(Into::into),
            machine: self.library_machine(),
            conversation: self.named_title().unwrap_or_default(),
            created: now,
            updated: now,
        }
    }

    fn write_library(&mut self, data: std::path::PathBuf, cx: &mut Context<Self>) {
        let writer = self.genui.kept.writer();
        let awaited = writer.is_awaited();
        if writer.is_idle() || (!awaited && self.genui.kept.is_gathering()) {
            return;
        }
        self.genui.kept.gather(!awaited);
        cx.spawn(async move |this, cx| {
            if !awaited {
                cx.background_executor().timer(GATHER).await;
                // Closed meanwhile, its tab had them written.
                let there = this.update(cx, |this, _| this.genui.kept.gather(false));
                if there.is_err() {
                    return;
                }
            }
            let written = cx
                .background_executor()
                .spawn(async move { writer.run(&data) })
                .await;
            // The tab can be closed by now, and the library is another.
            if written.iter().any(Done::changed) {
                cx.update(store::changed);
            }
            let _ = this.update(cx, |this, cx| this.library_written(written, cx));
        })
        .detach();
    }

    /// Write what still waits: the app quits.
    pub(super) fn finish_library(&mut self, cx: &App) {
        let writer = self.genui.kept.writer();
        if let Some(data) = store::data_dir(cx).filter(|_| !writer.is_idle()) {
            writer.run(&data);
        }
    }

    /// The tab closes: what waits is written at once, in the background.
    pub(super) fn close_library(&mut self, cx: &mut App) {
        store::write_out(self.genui.kept.writer(), cx);
    }

    fn library_written(&mut self, written: Vec<Done>, cx: &mut Context<Self>) {
        if written.is_empty() {
            return;
        }
        for done in written {
            let name = match self.genui.surface(&done.id) {
                Some(surface) if done.title.is_empty() => surface.title(cx),
                _ => done.title.clone(),
            };
            let say = |key| language::text(cx, key).replacen("{}", &name, 1);
            let refused = |key, size| {
                let text = say(key).replacen("{}", &human_size(size), 1);
                Notification::warning(text.replacen("{}", &human_size(MAX_BYTES), 1))
            };
            let tell = self.genui.kept.written(&done);
            let note = match done.outcome {
                Outcome::Saved => Notification::success(say("genui.library.saved")),
                Outcome::There { .. } => Notification::info(say("genui.library.already")),
                Outcome::NotSaved(Refusal::TooBig { size }) => {
                    refused("genui.library.too_big", size)
                }
                Outcome::NotSaved(Refusal::Io(error)) => {
                    let failed = say("genui.library.failed");
                    Notification::warning(failed.replacen("{}", &error.to_string(), 1))
                }
                Outcome::NotFollowed(Refusal::TooBig { size }) => {
                    refused("genui.library.outgrown", size)
                }
                Outcome::NotFollowed(Refusal::Io(error))
                | Outcome::NotBrought(Refusal::Io(error)) => {
                    eprintln!("gentle-shell-gpui: could not write in the library: {error}");
                    continue;
                }
                Outcome::Brought | Outcome::NotBrought(_) | Outcome::Followed(_) => continue,
            };
            if tell {
                self.note_of(&done.id, note, cx);
            }
        }
        self.library_told(cx);
    }

    /// The buttons say what is kept now.
    fn library_told(&mut self, cx: &mut Context<Self>) {
        // A surface that is away isn't touched while this window draws.
        if self.drawing {
            let this = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = this.update(cx, |this, cx| this.library_told(cx));
            });
            return;
        }
        self.genui.tell_kept(cx);
        cx.notify();
    }

    /// Show `note` where `id` is.
    fn note_of(&self, id: &str, note: Notification, cx: &mut Context<Self>) {
        let note = match self.genui.surface(id) {
            Some(surface) => self.note_there(surface, note, cx),
            None => Some(note),
        };
        if let Some(note) = note {
            self.toast(note, cx);
        }
    }
}
