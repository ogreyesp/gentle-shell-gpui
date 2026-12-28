//! What the library has of the conversation a tab shows, and what is on its
//! way there. It says which of its surfaces are kept without looking at the
//! disk, takes what they show now, and has it written in the background, one
//! after another. The session drives it (`session/library.rs`): it knows the
//! conversation and shows the notices.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};

use gentle_core::artifacts::{Artifact, Unsent};
use gpui_kit::{App, Global};

use super::{Followed, Origin, Put, Refusal, pins};
use crate::features::genui::Told;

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

/// Why one is to be written.
#[derive(Clone, Copy)]
enum Why {
    /// The user keeps it.
    Save,
    /// The same with one that is known to be there, in this folder or in
    /// another: `pinned`, or with its button.
    Again { pinned: bool },
    /// It was pinned before there was a library.
    Bring,
    /// The agent or the user went on with it.
    Follow,
}

/// What is to be written.
struct Job {
    why: Why,
    told: Told,
    from: Origin,
    when: u64,
}

/// Have the record of `told` written by `write`, with the changes the user
/// didn't send or, when they are what doesn't fit, without them: then, the
/// size it would have.
pub(super) fn fitting<T>(
    told: &Told,
    from: &Origin,
    when: u64,
    write: impl Fn(&Artifact) -> Result<T, Refusal>,
) -> (Result<T, Refusal>, Option<u64>) {
    let mut record = from.record(&told.seen, when);
    let Some(changed) = told.changed() else {
        return (write(&record), None);
    };
    record.unsent = Some(Unsent::Here);
    let agents = std::mem::replace(&mut record.spec, changed);
    match write(&record) {
        Err(Refusal::TooBig { size }) => {
            record.unsent = Some(Unsent::LeftOut);
            record.spec = agents;
            (write(&record), Some(size))
        }
        written => (written, None),
    }
}

impl Job {
    fn run(self, turn: u64, data: &Path) -> Done {
        let how = |write: &dyn Fn(&Artifact) -> Result<Outcome, Refusal>| {
            fitting(&self.told, &self.from, self.when, write)
        };
        let (outcome, left_out) = match self.why {
            Why::Save => how(&|it| super::save(data, it).map(|()| Outcome::Saved)),
            Why::Again { pinned } => how(&|it| {
                Ok(match super::save_here(data, it)? {
                    Put::Written => Outcome::Saved,
                    Put::There => Outcome::There { pinned },
                })
            }),
            Why::Bring => {
                let brought = how(&|it| super::add(data, it).map(|_| Outcome::Brought));
                let file = self.from.session.file_name().unwrap_or_default();
                if !matches!(brought.0, Err(Refusal::Io(_)))
                    && let Err(error) =
                        pins::settle(data, &file.to_string_lossy(), &self.told.seen.id)
                {
                    eprintln!("gentle-shell-gpui: could not note a pinned surface: {error}");
                }
                brought
            }
            Why::Follow => {
                how(&|it| super::follow(data, it, self.told.closed).map(Outcome::Followed))
            }
        };
        let failed = matches!((self.why, &outcome), (Why::Follow, Err(Refusal::Io(_))));
        Done {
            turn,
            id: self.told.seen.id.clone(),
            title: self.told.seen.title.clone(),
            left_out: left_out.filter(|_| outcome.is_ok()),
            outcome: outcome.unwrap_or_else(|refusal| match self.why {
                Why::Save | Why::Again { .. } => Outcome::NotSaved(refusal),
                Why::Bring => Outcome::NotBrought(refusal),
                Why::Follow => Outcome::NotFollowed(refusal),
            }),
            again: failed.then_some(self.told),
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
    /// It is without the changes the user didn't send, which would make it
    /// this big.
    pub left_out: Option<u64>,
    /// What couldn't be written now, and may be later.
    again: Option<Told>,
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

    /// Whether the user waits for one: the others are gathered.
    pub fn is_awaited(&self) -> bool {
        let jobs = hold(&self.0.jobs);
        jobs.iter().any(|(_, job)| !matches!(job.why, Why::Follow))
    }

    /// Whether all it was given is written, or couldn't be.
    pub fn is_done(&self) -> bool {
        let writing = self.0.writing.try_lock();
        !matches!(writing, Err(TryLockError::WouldBlock)) && self.is_idle()
    }

    fn push(&self, turn: u64, job: Job) {
        let mut jobs = hold(&self.0.jobs);
        // One that waits to be written goes as it is now; one that may be
        // there already isn't written, so it can't take this one's place.
        let same =
            |waits: &&mut (u64, Job)| waits.0 == turn && waits.1.told.seen.id == job.told.seen.id;
        let last = jobs.iter_mut().rev().find(same).map(|(_, waits)| waits);
        match (last, job.why) {
            (Some(waits), Why::Follow) if !matches!(waits.why, Why::Again { .. }) => {
                *waits = Job {
                    why: waits.why,
                    ..job
                };
            }
            _ => jobs.push_back((turn, job)),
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
            done.push(job.run(turn, data));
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
    there: Vec<String>,
    /// Those whose record can't be read.
    shut: Vec<String>,
    waiting: Vec<String>,
}

impl Look {
    pub fn run(self, data: &Path) -> Seen {
        let names = super::names(data);
        let has = |id: &String| names.contains(&super::record_name(&self.file, id));
        let (there, shut) = self.ids.into_iter().filter(has).partition(|id| {
            let name = super::record_name(&self.file, id);
            // It is there even when it can't be moved.
            super::moved_to(data, &name, &self.from).is_ok() || super::copies(data, &name).is_ok()
        });
        // Read after the names: one taken out meanwhile isn't new.
        let mut waiting = pins::waiting(data, &self.file);
        let unseen = pins::unseen(data, &self.file).into_iter();
        waiting.extend(unseen.filter(|id| !names.contains(&super::record_name(&self.file, id))));
        Seen {
            turn: self.turn,
            waiting,
            names,
            there,
            shut,
        }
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
    /// The surfaces that are kept, as they were last told; none when nobody
    /// told yet.
    noted: HashMap<String, Option<Told>>,
    /// Those whose record can't be read: they aren't looked for again.
    shut: HashSet<String>,
    /// Those the user just kept, until they are written.
    saving: HashSet<String>,
    /// Those that are another since, to be written.
    moved: Vec<Told>,
    /// Those that couldn't be, to be written with the next ones.
    failed: HashMap<String, Told>,
    /// Those kept while the conversation has no file.
    unsaved: Vec<String>,
    /// Those pinned before there was a library, not seen here yet.
    waiting: Vec<String>,
    /// What there is on disk isn't known, or isn't any more.
    unread: bool,
    reading: bool,
    /// The surfaces were read again since the last telling.
    synced: bool,
    /// Those that outgrew their record, or whose unsent changes did, which
    /// was told.
    outgrown: HashSet<String>,
    writer: Writer,
    /// What changes waits for more before it is written.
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
            let (data, left) = (super::data_dir(cx), cx.global::<Leaving>().0.clone());
            // Once the tabs there are have saved their changes.
            async move {
                for writer in left {
                    if let Some(data) = &data {
                        writer.run(data);
                    }
                }
            }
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

    /// What changes from now on is gathered, or not any more: how it was.
    pub fn gather(&mut self, on: bool) -> bool {
        std::mem::replace(&mut self.gathering, on)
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

    /// Whether what `id` is from now on goes in its record.
    pub fn follows(&self, id: &str) -> bool {
        self.noted.contains_key(id)
    }

    pub fn followed(&self) -> impl Iterator<Item = &String> {
        self.noted.keys()
    }

    /// Whether what the library has isn't known yet.
    pub fn is_looking(&self) -> bool {
        self.unread || self.reading
    }

    /// `id` as it was last told.
    pub fn told(&self, id: &str) -> Option<&Told> {
        self.noted.get(id)?.as_ref()
    }

    /// Whether the tab goes on to another conversation: number `conversation`
    /// of its own, saved in `session`.
    pub fn is_left_for(&self, conversation: u64, session: Option<&Path>) -> bool {
        let shelf = hold(&self.shelf);
        let name = session.and_then(Path::file_name);
        let name = name.map(|name| name.to_string_lossy());
        let another = name.is_some_and(|name| {
            let is = |own: &Option<String>| own.as_deref() == Some(&*name);
            shelf.file.is_some() && !is(&shelf.file) && !is(&self.left)
        });
        self.conversation != conversation || another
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
        self.failed.clear();
        self.unsaved.clear();
        self.waiting.clear();
        self.outgrown.clear();
        (self.unread, self.reading, self.synced) = (false, false, false);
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
        self.unread |= session.is_some();
    }

    /// Whether some wait for the conversation's file, which there is.
    pub fn has_unsaved(&self) -> bool {
        self.session.is_some() && !self.unsaved.is_empty()
    }

    /// Have those written, in the conversation `from`.
    pub fn save_unsaved(&mut self, from: &Origin) {
        for id in std::mem::take(&mut self.unsaved) {
            if let Some(told) = self.told(&id).cloned() {
                self.save(told, from);
            }
        }
        self.moved.clear();
    }

    /// One that is kept is now as `told` says: whether its record has to
    /// follow. One that isn't followed here can have one too: the agent closed
    /// it before anybody looked.
    pub fn follow(&mut self, told: Told) {
        let maybe = self.is_looking() || hold(&self.shelf).has(&told.seen.id);
        match self.noted.get_mut(&told.seen.id) {
            Some(noted) if noted.as_ref() != Some(&told) => *noted = Some(told.clone()),
            None if maybe => {}
            _ => return,
        }
        // Without a file yet, it goes in whole once there is one.
        if self.session.is_some() {
            self.moved.push(told);
        }
    }

    /// The conversation's surfaces were read again.
    pub fn note_sync(&mut self) {
        self.synced = true;
    }

    /// Whether they were since the last call.
    pub fn take_sync(&mut self) -> bool {
        std::mem::take(&mut self.synced)
    }

    /// The surface `id` came to the conversation: one that is kept is
    /// followed.
    pub fn meet(&mut self, id: &str) {
        let known = self.noted.contains_key(id) || self.shut.contains(id);
        self.unread |= !known && hold(&self.shelf).has(id);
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
                || (self.unread && !self.reading)
                || (self.synced && !self.noted.is_empty())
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
        if self.reading || !self.unread {
            return None;
        }
        let file = hold(&self.shelf).file.clone()?;
        (self.unread, self.reading) = (false, true);
        // The others are known.
        let new = ids.filter(|id| !self.follows(id));
        Some(Look {
            turn: self.turn,
            from,
            file,
            ids: new.cloned().collect(),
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
        for id in seen.there {
            self.noted.entry(id).or_insert(None);
        }
        // The conversation may have gone on since they were written.
        self.synced = true;
        self.shut.extend(seen.shut);
        // One that was pinned here is on its way.
        self.waiting = seen.waiting;
        self.waiting.retain(|id| !self.noted.contains_key(id));
        true
    }

    /// The user keeps `told`, of the conversation `from`; without one it
    /// waits until there is ([`Self::session`]).
    pub fn take(&mut self, told: Told, from: Option<&Origin>) {
        let id = told.seen.id.clone();
        self.noted.insert(id.clone(), Some(told.clone()));
        match from {
            Some(from) => self.save(told, from),
            None => self.unsaved.push(id),
        }
    }

    /// The user keeps `told`, which is there: here, or in the folder its
    /// conversation was in before.
    pub fn keep_here(&self, told: Told, from: &Origin, pinned: bool) {
        self.write(Why::Again { pinned }, told, from);
    }

    fn write(&self, why: Why, told: Told, from: &Origin) {
        let job = Job {
            why,
            told,
            from: from.clone(),
            when: super::now(),
        };
        self.writer.push(self.turn, job);
    }

    fn save(&mut self, told: Told, from: &Origin) {
        self.expect(&told.seen.id);
        self.write(Why::Save, told, from);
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
    pub fn bring(&mut self, told: Told, from: &Origin) {
        let id = &told.seen.id;
        self.waiting.retain(|waiting| waiting != id);
        self.noted.insert(id.clone(), Some(told.clone()));
        self.expect(id);
        self.write(Why::Bring, told, from);
    }

    /// Have those that are another written, in the conversation `from`, and
    /// those that couldn't be before.
    pub fn write_moved(&mut self, from: &Origin) {
        let failed = std::mem::take(&mut self.failed);
        for told in failed.into_values() {
            self.write(Why::Follow, told, from);
        }
        for told in std::mem::take(&mut self.moved) {
            self.write(Why::Follow, told, from);
        }
    }

    /// What came of one that was to be written; whether it is for the user to
    /// know. Of a conversation that left the tab, only what the user asked.
    pub fn written(&mut self, done: &mut Done) -> bool {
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
            Outcome::Followed(Followed::Written | Followed::Same) if done.left_out.is_none() => {
                self.outgrown.remove(id);
            }
            Outcome::Followed(_) => {}
            // Once, until one fits again.
            Outcome::NotFollowed(Refusal::TooBig { .. }) => {
                return self.outgrown.insert(id.to_string());
            }
            Outcome::NotFollowed(Refusal::Io(_)) => {
                self.failed
                    .extend(done.again.take().map(|told| (done.id.clone(), told)));
            }
        }
        let outgrew = done.left_out.is_some() && self.outgrown.insert(id.to_string());
        asked || outgrew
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
