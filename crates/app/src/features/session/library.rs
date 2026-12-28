//! The library of the project (`features/artifacts`), from a conversation:
//! what the user keeps of it, by pinning it or with its button, goes there,
//! and what was kept follows what the conversation shows. Nothing comes back
//! from there. The files are written in the background, but for quitting; the
//! notices are this tab's.

use std::collections::HashSet;
use std::time::Duration;

use gentle_core::artifacts::{self, MAX_BYTES};
use gentle_core::attachments::human_size;
use gentle_core::genui::Snapshot;
use gentle_core::tabular::Plain;
use gpui_kit::component::notification::Notification;
use gpui_kit::*;

use super::SessionView;
use crate::features::artifacts::store::{self, Done, Origin, Outcome, Refusal};
use crate::features::genui::{self, Surface, TODO_BOARD, TODO_SURFACE, Told};
use crate::shared::language;

/// How long what the agent or the user changed waits for more: it is written
/// once for a burst.
const GATHER: Duration = Duration::from_millis(300);

impl SessionView {
    /// The tab goes on to another conversation, or another folder: the records
    /// of the one it had are as it was last shown, with the changes not sent.
    pub(super) fn leave_library(&mut self, cx: &mut Context<Self>) {
        self.genui.tell_library(None, false, cx);
        self.write_told(cx);
        if !self.genui.kept.writer().is_idle() {
            self.write_library(true, cx);
        }
    }

    /// Say in which file the conversation is, before its surfaces are read.
    pub(super) fn place_library(&mut self, session: Option<&std::path::Path>, cx: &App) {
        self.genui.kept.turn_to(self.conversation());
        self.genui.kept.place(session);
        if self.genui.kept.has_unsaved()
            && let Some(from) = self.library_origin(cx)
        {
            self.tell_library(false, cx);
            self.genui.kept.save_unsaved(&from);
        }
    }

    /// Have what is due written and looked for. With nothing kept nothing is.
    pub(super) fn sync_library(&mut self, cx: &mut Context<Self>) {
        if !self.genui.kept.is_due() || store::data_dir(cx).is_none() {
            return;
        }
        self.look_in_library(cx);
        self.bring_pinned(cx);
        if self.genui.kept.take_sync() {
            self.tell_library(false, cx);
        }
        self.write_told(cx);
        let writer = self.genui.kept.writer();
        if !writer.is_idle() {
            self.write_library(writer.is_awaited(), cx);
        }
    }

    /// Something the user did here, or its answer, changed a surface.
    pub(super) fn library_edited(&mut self, cx: &mut Context<Self>) {
        if self.genui.kept.followed().next().is_some() {
            self.write_library(false, cx);
        }
    }

    /// Say what each one that is kept shows now; the `last` time, those
    /// nobody looked for yet too.
    fn tell_library(&mut self, last: bool, cx: &App) {
        let live = self.history.live().unwrap_or(&self.transcript);
        self.genui.tell_library(Some(&live.items), last, cx);
    }

    /// Have those that are another written the next time.
    fn write_told(&mut self, cx: &App) {
        if let Some(from) = self.library_origin(cx) {
            self.genui.kept.write_moved(&from);
        }
    }

    /// The library is another now: what was taken out isn't here any more.
    pub(super) fn library_changed(&mut self, cx: &mut Context<Self>) {
        self.genui.kept.look_again();
        self.sync_library(cx);
    }

    /// The surfaces the conversation has, with older pages on screen too.
    fn surface_ids(&self) -> HashSet<String> {
        let live = self.history.live().unwrap_or(&self.transcript);
        let mut ids = genui::shown_ids(&live.items);
        ids.extend(self.genui.ids().cloned());
        ids
    }

    fn look_in_library(&mut self, cx: &mut Context<Self>) {
        let ids = self.surface_ids();
        let (Some(from), Some(data)) = (self.library_origin(cx), store::data_dir(cx)) else {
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
                let ids = this.surface_ids();
                ids.iter().for_each(|id| this.genui.kept.meet(id));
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
        let Some(from) = self.library_origin(cx).filter(|_| !ids.is_empty()) else {
            return;
        };
        for id in ids {
            if let Some(told) = self.told(&id, cx) {
                self.genui.kept.bring(told, &from);
            }
        }
        self.library_told(cx);
    }

    /// The surface `id` as this conversation has it.
    fn told(&mut self, id: &str, cx: &App) -> Option<Told> {
        let live = self.history.live().unwrap_or(&self.transcript);
        let told = self.genui.told(id, &live.items, cx);
        told.or_else(|| self.genui.told(id, &self.transcript.items, cx))
    }

    /// `surface` goes in the library as it is now; `pinned`, because it was
    /// pinned.
    pub(super) fn keep_surface(&mut self, surface: &Surface, pinned: bool, cx: &mut Context<Self>) {
        let id = surface.id(cx);
        // The app's own list of tasks is the agent's, live.
        if [TODO_SURFACE, TODO_BOARD].contains(&id.as_str()) {
            return;
        }
        let told = self.told(&id, cx);
        let told = told.unwrap_or_else(|| Told::new(surface.written(cx)));
        self.keep_told(told, surface.title(cx), pinned, cx);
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
        self.keep_told(Told::new(seen), title, false, cx);
    }

    /// `told` goes in the library, called `name` in what is said of it.
    fn keep_told(&mut self, told: Told, name: String, pinned: bool, cx: &mut Context<Self>) {
        let id = told.seen.id.clone();
        let say = |key| language::text(cx, key).replacen("{}", &name, 1);
        let from = self.library_origin(cx);
        let waits = from.is_none();
        let there = self.genui.kept.has(&id);
        if there && waits {
            if !pinned {
                let note = Notification::info(say("genui.library.waiting"));
                self.note_of(&id, note, cx);
            }
            return;
        }
        if store::data_dir(cx).is_none() {
            if !pinned {
                let why = language::text(cx, "genui.library.no_folder");
                let failed = say("genui.library.failed").replacen("{}", &why, 1);
                self.note_of(&id, Notification::warning(failed), cx);
            }
            return;
        }
        if waits && !pinned {
            let note = Notification::info(say("genui.library.waiting"));
            self.note_of(&id, note, cx);
        }
        match from.as_ref().filter(|_| there) {
            Some(from) => self.genui.kept.keep_here(told, from, pinned),
            None => {
                self.genui.kept.take(told, from.as_ref());
                self.library_told(cx);
            }
        }
        self.write_library(true, cx);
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

    /// Write what waits: `now`, as what the user keeps is, or a moment from
    /// now, as it is by then.
    fn write_library(&mut self, now: bool, cx: &mut Context<Self>) {
        let Some(data) = store::data_dir(cx) else {
            return;
        };
        let writer = self.genui.kept.writer();
        if !now && self.genui.kept.gather(true) {
            return;
        }
        cx.spawn(async move |this, cx| {
            if !now {
                cx.background_executor().timer(GATHER).await;
                let there = this.update(cx, |this, cx| {
                    this.genui.kept.gather(false);
                    this.tell_library(false, cx);
                    this.write_told(cx);
                });
                // Closed meanwhile, its tab had them written.
                if there.is_err() || writer.is_idle() {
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

    /// The app quits: what writes what still waits. The changes not sent were
    /// settled before.
    pub(super) fn finish_library(&mut self, cx: &App) -> impl FnOnce() + use<> {
        self.tell_library(true, cx);
        self.write_told(cx);
        let writer = self.genui.kept.writer();
        let data = store::data_dir(cx).filter(|_| !writer.is_idle());
        move || {
            if let Some(data) = data {
                writer.run(&data);
            }
        }
    }

    /// The tab closes: what waits is written at once, in the background. The
    /// changes not sent were settled before.
    pub(super) fn close_library(&mut self, cx: &mut App) {
        self.tell_library(true, cx);
        self.write_told(cx);
        store::write_out(self.genui.kept.writer(), cx);
    }

    fn library_written(&mut self, written: Vec<Done>, cx: &mut Context<Self>) {
        if written.is_empty() {
            return;
        }
        for mut done in written {
            let name = match self.genui.surface(&done.id) {
                Some(surface) if done.title.is_empty() => surface.title(cx),
                _ => done.title.clone(),
            };
            let say = |key| language::text(cx, key).replacen("{}", &name, 1);
            let refused = |key, size| {
                let text = say(key).replacen("{}", &human_size(size), 1);
                Notification::warning(text.replacen("{}", &human_size(MAX_BYTES), 1))
            };
            let tell = self.genui.kept.written(&mut done);
            let left_out = done.left_out;
            let note = match done.outcome {
                Outcome::Saved | Outcome::Brought | Outcome::Followed(_) if left_out.is_some() => {
                    refused("genui.library.left_out", left_out.unwrap_or_default())
                }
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
