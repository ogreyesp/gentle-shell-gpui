//! What the library has of the conversation a tab shows, and what is on its
//! way there. It says which of its surfaces are kept without looking at the
//! disk, takes the new versions of those, and has them written in the
//! background, one after another. The session drives it
//! (`session/library.rs`): it knows the conversation and shows the notices.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gentle_core::artifacts::Artifact;
use gentle_core::genui::Snapshot;
use gpui_kit::{App, Global};
use serde_json::Value;

use super::{Followed, Origin, Put, Refusal, pins};

/// Which of a conversation's are in the library. It is shared with what
/// draws the answers, which has no conversation at hand.
#[derive(Default)]
pub struct Shelf {
    /// The name of the conversation's file; none until it has one.
    file: Option<String>,
    /// The names of all the records there are.
    names: HashSet<String>,
}

impl Shelf {
    pub fn has(&self, id: &str) -> bool {
        let name = self.file.as_ref().map(|file| super::record_name(file, id));
        name.is_some_and(|name| self.names.contains(&name))
    }
}

pub(super) fn hold<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What is to be written.
enum Job {
    /// The user keeps it.
    Save(Artifact),
    /// The same with one that is known to be there, in this folder or in
    /// another: `pinned`, or with its button.
    Again { artifact: Artifact, pinned: bool },
    /// It was pinned before there was a library.
    Bring(Artifact),
    /// The agent went on with it.
    Follow {
        name: String,
        seen: Snapshot,
        from: Origin,
        when: u64,
    },
}

impl Job {
    fn id(&self) -> &str {
        match self {
            Self::Save(artifact) | Self::Bring(artifact) | Self::Again { artifact, .. } => {
                &artifact.id
            }
            Self::Follow { seen, .. } => &seen.id,
        }
    }

    fn title(&self) -> String {
        match self {
            Self::Save(artifact) | Self::Bring(artifact) | Self::Again { artifact, .. } => {
                artifact.title.clone()
            }
            Self::Follow { seen, .. } => seen.title.clone(),
        }
    }

    fn run(self, data: &Path) -> Outcome {
        match self {
            Self::Save(artifact) => match super::save(data, &artifact) {
                Ok(()) => Outcome::Saved,
                Err(refusal) => Outcome::NotSaved(refusal),
            },
            Self::Again { artifact, pinned } => match super::save_here(data, &artifact) {
                Ok(Put::Written) => Outcome::Saved,
                Ok(Put::There) => Outcome::There { pinned },
                Err(refusal) => Outcome::NotSaved(refusal),
            },
            Self::Bring(artifact) => {
                let brought = super::add(data, &artifact);
                let file = artifact.key().file;
                if !matches!(brought, Err(Refusal::Io(_)))
                    && let Err(error) = pins::settle(data, &file, &artifact.id)
                {
                    eprintln!("gentle-shell-gpui: could not note a pinned surface: {error}");
                }
                match brought {
                    Ok(_) => Outcome::Brought,
                    Err(refusal) => Outcome::NotBrought(refusal),
                }
            }
            Self::Follow {
                name,
                seen,
                from,
                when,
            } => match super::follow(data, &name, &seen, &from, when) {
                Ok(followed) => Outcome::Followed(followed),
                Err(refusal) => Outcome::NotFollowed(refusal),
            },
        }
    }
}

/// How writing one went.
pub enum Outcome {
    Saved,
    There { pinned: bool },
    NotSaved(Refusal),
    Brought,
    NotBrought(Refusal),
    Followed(Followed),
    NotFollowed(Refusal),
}

pub struct Done {
    /// The conversation it is of.
    turn: u64,
    pub id: String,
    pub title: String,
    pub outcome: Outcome,
}

impl Done {
    /// Whether the library is another now.
    pub fn changed(&self) -> bool {
        use Outcome::{Brought, Followed as Went, Saved};
        matches!(self.outcome, Saved | Brought | Went(Followed::Written))
    }
}

/// Writes what a tab gives it, in that order, whoever runs it.
#[derive(Clone, Default)]
pub struct Writer(Arc<Queue>);

#[derive(Default)]
struct Queue {
    jobs: Mutex<VecDeque<(u64, Job)>>,
    /// Held while one is written: none goes before the one it follows.
    writing: Mutex<()>,
}

impl Writer {
    pub fn is_idle(&self) -> bool {
        hold(&self.0.jobs).is_empty()
    }

    /// Whether the user waits for one: the agent's versions are gathered.
    pub fn is_awaited(&self) -> bool {
        let jobs = hold(&self.0.jobs);
        jobs.iter()
            .any(|(_, job)| !matches!(job, Job::Follow { .. }))
    }

    fn push(&self, turn: u64, job: Job) {
        let mut jobs = hold(&self.0.jobs);
        // One that waits to be written goes as it is now.
        let same = |waits: &&mut (u64, Job)| waits.0 == turn && waits.1.id() == job.id();
        let last = jobs.iter_mut().rev().find(same).map(|(_, waits)| waits);
        match (last, job) {
            (Some(Job::Save(artifact) | Job::Bring(artifact)), Job::Follow { seen, when, .. }) => {
                artifact.version = seen.version;
                artifact.kind = seen.kind;
                artifact.title = seen.title;
                artifact.spec = seen.spec;
                artifact.updated = when;
            }
            (Some(last @ Job::Follow { .. }), job @ Job::Follow { .. }) => *last = job,
            (_, job) => jobs.push_back((turn, job)),
        }
    }

    /// Write all that waits.
    pub fn run(&self, data: &Path) -> Vec<Done> {
        let _writing = hold(&self.0.writing);
        let mut done = Vec::new();
        loop {
            let next = hold(&self.0.jobs).pop_front();
            let Some((turn, job)) = next else {
                return done;
            };
            let (id, title) = (job.id().to_string(), job.title());
            done.push(Done {
                turn,
                id,
                title,
                outcome: job.run(data),
            });
        }
    }
}

/// Looks for a conversation's records, off the UI thread.
pub struct Look {
    turn: u64,
    from: Origin,
    file: String,
    ids: Vec<String>,
}

/// What it found.
pub struct Seen {
    turn: u64,
    names: HashSet<String>,
    records: Vec<Snapshot>,
    /// The user's changes each one has.
    edits: Vec<(String, Option<Value>)>,
    /// Those whose record can't be read.
    shut: HashSet<String>,
    waiting: Vec<String>,
}

impl Look {
    pub fn run(self, data: &Path) -> Seen {
        let names = super::names(data);
        let (mut records, mut shut) = (Vec::new(), HashSet::new());
        let mut edits = Vec::new();
        for id in self.ids {
            let name = super::record_name(&self.file, &id);
            if !names.contains(&name) {
                continue;
            }
            let moved = super::moved_to(data, &name, &self.from);
            let there = moved.unwrap_or_else(|_| {
                let there = super::copies(data, &name).unwrap_or_default();
                there.into_iter().next().map(|(_, artifact)| artifact)
            });
            match there {
                Some(artifact) => {
                    records.push(noted(&artifact));
                    edits.push((id, artifact.edits));
                }
                None => {
                    shut.insert(id);
                }
            }
        }
        Seen {
            turn: self.turn,
            names,
            records,
            edits,
            shut,
            waiting: pins::waiting(data, &self.file),
        }
    }
}

fn noted(artifact: &Artifact) -> Snapshot {
    Snapshot {
        id: artifact.id.clone(),
        version: artifact.version,
        kind: artifact.kind.clone(),
        title: artifact.title.clone(),
        spec: artifact.spec.clone(),
        closed: false,
    }
}

#[derive(Default)]
pub struct Kept {
    shelf: Arc<Mutex<Shelf>>,
    /// The conversation's file, whose name the shelf has.
    session: Option<PathBuf>,
    /// The name of the file of the conversation that went, which the tab can
    /// still say until its backend names the new one's.
    left: Option<String>,
    /// The conversation shown, by the session's count of them.
    conversation: u64,
    /// Counts the files it was in: what comes back late isn't taken for this
    /// one's.
    turn: u64,
    /// The surfaces that are kept, as they were last seen.
    noted: HashMap<String, Snapshot>,
    /// Those whose record can't be read: they aren't looked for again.
    shut: HashSet<String>,
    /// Those the user just kept, until they are written.
    saving: HashSet<String>,
    /// Those the agent went on with, to be written.
    moved: Vec<Snapshot>,
    /// Those kept while the conversation has no file.
    unsaved: Vec<Artifact>,
    /// Those pinned before there was a library, not seen here yet.
    waiting: Vec<String>,
    /// What there is on disk isn't known, or isn't any more.
    unread: bool,
    reading: bool,
    /// Those that are known whose changes, made in the library, are to be
    /// read again, and what the last look found of them.
    asked: HashSet<String>,
    found: Vec<(String, Option<Value>)>,
    /// What the user had changed in those the agent closed, for the record of
    /// the ones that have it.
    orphans: HashMap<String, Value>,
    /// Those that outgrew their record, which was told.
    outgrown: HashSet<String>,
    writer: Writer,
    /// The agent's versions wait for others before they are written.
    gathering: bool,
}

/// What tabs that are gone still have to write.
#[derive(Default)]
struct Leaving(Vec<Writer>);

impl Global for Leaving {}

/// Have all `writer` has written now, without its tab, in the background; the
/// app doesn't quit before it is.
pub fn write_out(writer: Writer, cx: &mut App) {
    let Some(data) = super::data_dir(cx).filter(|_| !writer.is_idle()) else {
        return;
    };
    if !cx.has_global::<Leaving>() {
        cx.set_global(Leaving::default());
        cx.on_app_quit(|cx| {
            if let Some(data) = super::data_dir(cx) {
                for writer in &cx.global::<Leaving>().0 {
                    writer.run(&data);
                }
            }
            async {}
        })
        .detach();
    }
    cx.global_mut::<Leaving>().0.push(writer.clone());
    cx.spawn(async move |cx| {
        let queue = writer.0.clone();
        let work = async move { writer.run(&data) };
        let written = cx.background_executor().spawn(work).await;
        cx.update(|cx| {
            let leaving = &mut cx.global_mut::<Leaving>().0;
            leaving.retain(|it| !Arc::ptr_eq(&it.0, &queue));
            if written.iter().any(Done::changed) {
                super::changed(cx);
            }
        });
    })
    .detach();
}

impl Kept {
    pub fn shelf(&self) -> Arc<Mutex<Shelf>> {
        self.shelf.clone()
    }

    pub fn writer(&self) -> Writer {
        self.writer.clone()
    }

    pub fn is_gathering(&self) -> bool {
        self.gathering
    }

    pub fn gather(&mut self, on: bool) {
        self.gathering = on;
    }

    /// Whether `id`, a surface's or one made of what it holds, is in the
    /// library. (A surface's record that can't be read isn't.)
    pub fn has(&self, id: &str) -> bool {
        self.follows(id) || (id.contains(':') && hold(&self.shelf).has(id))
    }

    /// The conversation's file, once it has one.
    pub fn session(&self) -> Option<&Path> {
        self.session.as_deref()
    }

    /// Whether the agent's next version of `id` goes in its record.
    pub fn follows(&self, id: &str) -> bool {
        self.noted.contains_key(id)
    }

    /// The tab shows its conversation number `conversation` from now on.
    pub fn turn_to(&mut self, conversation: u64) {
        if std::mem::replace(&mut self.conversation, conversation) == conversation {
            return;
        }
        let had = hold(&self.shelf).file.take();
        self.left = had.or(self.left.take());
        self.forget();
    }

    fn forget(&mut self) {
        self.session = None;
        self.turn += 1;
        self.noted.clear();
        self.shut.clear();
        self.saving.clear();
        self.moved.clear();
        self.unsaved.clear();
        self.waiting.clear();
        self.outgrown.clear();
        self.asked.clear();
        self.found.clear();
        self.orphans.clear();
        (self.unread, self.reading) = (false, false);
    }

    /// The backend says which file its conversation is in: what the tab says
    /// of it holds from now on.
    pub fn settle(&mut self) {
        self.left = None;
    }

    /// The conversation is saved in `session` (none: nowhere yet).
    pub fn place(&mut self, session: Option<&Path>) {
        if self.session.as_deref() == session {
            return;
        }
        let name = session.and_then(Path::file_name);
        let name = name.map(|name| name.to_string_lossy().into_owned());
        if name.is_some() && name == self.left {
            return;
        }
        let was = std::mem::replace(&mut hold(&self.shelf).file, name.clone());
        if was.is_some() && was != name {
            self.forget();
        }
        self.session = session.map(Path::to_path_buf);
        let Some(session) = session else { return };
        self.unread = true;
        for mut artifact in std::mem::take(&mut self.unsaved) {
            artifact.session = Some(session.to_path_buf());
            if let Some(now) = self.noted.get(&artifact.id) {
                artifact.version = now.version;
                artifact.kind = now.kind.clone();
                artifact.title = now.title.clone();
                artifact.spec = now.spec.clone();
            }
            self.save(artifact);
        }
        self.moved.clear();
    }

    /// The agent shows `seen`: whether its record has to follow. One that
    /// isn't kept costs this look.
    pub fn follow(&mut self, seen: &Snapshot) {
        let Some(noted) = self.noted.get_mut(&seen.id) else {
            return;
        };
        if noted != seen {
            *noted = seen.clone();
            self.moved.push(seen.clone());
        }
    }

    /// The surface `id` came to the conversation: one that is kept is
    /// followed.
    pub fn meet(&mut self, id: &str) {
        let known = self.noted.contains_key(id) || self.shut.contains(id);
        self.unread |= !known && hold(&self.shelf).has(id);
    }

    /// `id` is here again: it could be changed in the library meanwhile.
    pub fn ask(&mut self, id: &str) {
        if self.noted.contains_key(id) {
            self.asked.insert(id.to_string());
        }
    }

    /// The changes made in the library to those of here are read again.
    pub fn ask_all(&mut self) {
        self.asked.extend(self.noted.keys().cloned());
    }

    /// The agent closed `id`, in which the user had changed `edits`.
    pub fn orphan(&mut self, id: &str, edits: Value) {
        self.orphans.insert(id.to_string(), edits);
        self.asked.insert(id.to_string());
    }

    pub fn take_orphan(&mut self, id: &str) -> Option<Value> {
        self.orphans.remove(id)
    }

    /// What the last look found of the changes made in the library.
    pub fn take_found(&mut self) -> Vec<(String, Option<Value>)> {
        std::mem::take(&mut self.found)
    }

    /// Whether what the records have isn't known yet.
    pub fn is_looking(&self) -> bool {
        self.unread || self.reading || !self.asked.is_empty()
    }

    /// The name of the record of `id`, once the conversation has a file.
    pub fn name_of(&self, id: &str) -> Option<String> {
        let shelf = hold(&self.shelf);
        Some(super::record_name(shelf.file.as_ref()?, id))
    }

    pub fn title_of(&self, id: &str) -> Option<String> {
        self.noted.get(id).map(|noted| noted.title.clone())
    }

    /// The library changed: what this has of it is looked at again.
    pub fn look_again(&mut self) {
        self.shut.clear();
        self.unread |= self.session.is_some();
    }

    /// Whether anything is to be asked of the disk.
    pub fn is_due(&self) -> bool {
        self.session.is_some()
            && (!self.moved.is_empty()
                || (!self.reading && (self.unread || !self.asked.is_empty()))
                || !self.waiting.is_empty()
                || !self.writer.is_idle())
    }

    /// The look at the disk that is due, for the conversation `from` with the
    /// surfaces `ids`.
    pub fn look<'a>(
        &mut self,
        ids: impl Iterator<Item = &'a String>,
        from: Origin,
    ) -> Option<Look> {
        if self.reading || (!self.unread && self.asked.is_empty()) {
            return None;
        }
        let file = hold(&self.shelf).file.clone()?;
        (self.unread, self.reading) = (false, true);
        let asked = std::mem::take(&mut self.asked);
        let orphans = self.orphans.keys().cloned();
        let new = ids.filter(|id| !self.orphans.contains_key(*id));
        // The others are known.
        let new = new.filter(|id| !self.follows(id) || asked.contains(*id));
        Some(Look {
            turn: self.turn,
            from,
            file,
            ids: new.cloned().chain(orphans).collect(),
        })
    }

    /// What a look found; whether it is still this conversation's.
    pub fn looked(&mut self, seen: Seen) -> bool {
        if seen.turn != self.turn {
            return false;
        }
        self.reading = false;
        {
            let mut shelf = hold(&self.shelf);
            let file = shelf.file.clone().unwrap_or_default();
            shelf.names = seen.names;
            // Those on their way were not there yet.
            for id in &self.saving {
                shelf.names.insert(super::record_name(&file, id));
            }
            self.noted.retain(|id, _| shelf.has(id));
        }
        for record in seen.records {
            self.noted.entry(record.id.clone()).or_insert(record);
        }
        self.shut.extend(seen.shut);
        // One the agent closed that isn't kept takes its changes with it.
        let there = |id: &String| seen.edits.iter().any(|(own, _)| own == id);
        self.orphans.retain(|id, _| there(id));
        self.found = seen.edits;
        self.waiting = seen.waiting;
        true
    }

    /// The user keeps `artifact`. It waits, while the conversation has no
    /// file ([`Self::session`]).
    pub fn take(&mut self, artifact: Artifact) {
        self.noted.insert(artifact.id.clone(), noted(&artifact));
        match self.session {
            Some(_) => self.save(artifact),
            None => self.unsaved.push(artifact),
        }
    }

    /// The user keeps `artifact`, which is there: here, or in the folder its
    /// conversation was in before.
    pub fn keep_here(&self, artifact: Artifact, pinned: bool) {
        self.writer.push(self.turn, Job::Again { artifact, pinned });
    }

    fn save(&mut self, artifact: Artifact) {
        self.expect(&artifact.id);
        self.writer.push(self.turn, Job::Save(artifact));
    }

    /// `id` is about to be there.
    fn expect(&mut self, id: &str) {
        self.saving.insert(id.to_string());
        let mut shelf = hold(&self.shelf);
        if let Some(file) = shelf.file.clone() {
            shelf.names.insert(super::record_name(&file, id));
        }
    }

    /// The ones pinned before there was a library that wait to be seen here.
    pub fn waiting(&self) -> &[String] {
        &self.waiting
    }

    /// One of them is here.
    pub fn bring(&mut self, artifact: Artifact) {
        self.waiting.retain(|id| *id != artifact.id);
        self.noted.insert(artifact.id.clone(), noted(&artifact));
        self.expect(&artifact.id);
        self.writer.push(self.turn, Job::Bring(artifact));
    }

    /// Have what the agent went on with written, in the conversation `from`.
    pub fn write_moved(&mut self, from: &Origin) {
        if self.moved.is_empty() {
            return;
        }
        let file = hold(&self.shelf).file.clone().unwrap_or_default();
        for seen in std::mem::take(&mut self.moved) {
            let job = Job::Follow {
                name: super::record_name(&file, &seen.id),
                seen,
                from: from.clone(),
                when: super::now(),
            };
            self.writer.push(self.turn, job);
        }
    }

    /// What came of one that was to be written; whether it is for the user to
    /// know. Of a conversation that left the tab, only what the user asked.
    pub fn written(&mut self, done: &Done) -> bool {
        let asked = match done.outcome {
            Outcome::Saved | Outcome::NotSaved(_) => true,
            Outcome::There { pinned } => !pinned,
            _ => false,
        };
        if done.turn != self.turn {
            return asked;
        }
        let id = done.id.as_str();
        match &done.outcome {
            Outcome::Saved | Outcome::There { .. } | Outcome::Brought => {
                self.saving.remove(id);
            }
            Outcome::NotSaved(_) | Outcome::NotBrought(_) => {
                self.saving.remove(id);
                self.drop_out(id);
            }
            Outcome::Followed(Followed::Gone) => self.drop_out(id),
            Outcome::Followed(Followed::Written | Followed::Same) => {
                self.outgrown.remove(id);
            }
            // Once, until one fits again.
            Outcome::NotFollowed(Refusal::TooBig { .. }) => {
                return self.outgrown.insert(id.to_string());
            }
            // Tried again with the next thing the agent shows.
            Outcome::NotFollowed(Refusal::Io(_)) => {
                if let Some(noted) = self.noted.get_mut(id) {
                    noted.version = u64::MAX;
                }
            }
        }
        asked
    }

    /// `id` isn't in the library any more.
    fn drop_out(&mut self, id: &str) {
        self.noted.remove(id);
        let mut shelf = hold(&self.shelf);
        if let Some(file) = shelf.file.clone() {
            shelf.names.remove(&super::record_name(&file, id));
        }
    }
}
