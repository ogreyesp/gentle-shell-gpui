//! The backend's lifecycle: starting it, restarting it on the same
//! conversation (now or once the turn ends), resuming a saved session and
//! the conversation state a fresh start or switch resets.

use std::hash::{BuildHasher as _, RandomState};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use gpui_kit::App;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::notification::Notification;
use gpui_kit::*;
use pi_rpc::PiProcess;

use pi_rpc::desktop_rpc::DesktopMethod;
use pi_rpc::extensions::RELOAD_MODELS;

use super::command_center::Refused;
use super::rpc::UNSEEN_TURN_CHECK;
use super::state::desktop::Step;
use super::state::desktop::permission::Report;
use super::state::{BackendStatus, Link, ModelsReload, Preload, Preloaded, Provisional};
use super::view;
use super::{ReadFailure, ReadOutcome, ReadRequest, ReadSupport};
use super::{SessionEvent, SessionView, attachments};
use crate::shared::language;
use gentle_core::remote_machines::{ServerTrouble, local_agent_error};
use gentle_core::transcript::{NoticeLevel, Transcript};

/// How often a change that waits for the work left in the background looks
/// whether it is over.
const WORK_POLL: Duration = Duration::from_secs(1);

/// How long that work holds a change with nothing more said of it, on a Shell
/// that doesn't list it.
pub(super) const UNCONFIRMED_WORK: Duration = Duration::from_secs(10 * 60);

/// How long lists that are on their way hold it.
pub(super) const LISTS_WAIT: Duration = Duration::from_secs(30);

/// How often a tab waiting for setup looks whether it is done.
const SETUP_POLL: Duration = Duration::from_millis(500);

/// The session the file at `path` is of, by its header: its name may say
/// another (a copy).
fn file_session(path: &std::path::Path) -> Option<String> {
    use std::io::BufRead as _;
    let file = std::io::BufReader::new(std::fs::File::open(path).ok()?);
    let header = file.lines().next()?.ok()?;
    let header: serde_json::Value = serde_json::from_str(&header).ok()?;
    header["id"].as_str().map(str::to_string)
}

/// What a `reload_credentials` answer means for the tab.
#[derive(Debug, PartialEq, Eq)]
enum Settled {
    /// The registry was rebuilt in place: re-read the models.
    Reloaded,
    /// The backend was replaced before it answered; it read the
    /// credentials when it started.
    Restarted,
    /// Not reloaded: restart the tab, as without the method.
    Restart,
}

fn credentials_settled(outcome: &ReadOutcome) -> Settled {
    match outcome {
        ReadOutcome::CredentialsReloaded(result) if result.reloaded && !result.aborted => {
            Settled::Reloaded
        }
        ReadOutcome::Failed(ReadFailure::Dropped) => Settled::Restarted,
        _ => Settled::Restart,
    }
}

impl SessionView {
    /// Start the backend unless it was started before. Idempotent.
    pub fn ensure_started(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.backend.started {
            return;
        }
        self.start(window, cx);
        self.animate_banner(cx);
    }

    /// Bloom the rose and write the wordmark in over
    /// [`crate::shared::banner::WRITE`]; the banner paces it.
    fn animate_banner(&mut self, cx: &mut Context<Self>) {
        self.banner_reveal = 0.0;
        self._banner_anim = cx.spawn(async move |this, cx| {
            const FRAME: Duration = Duration::from_millis(16);
            let frames = (crate::shared::banner::WRITE.as_millis() / FRAME.as_millis()) as u32;
            for frame in 1..=frames {
                cx.background_executor().timer(FRAME).await;
                crate::shared::diagnostics::tick();
                let t = frame as f32 / frames as f32;
                if this
                    .update(cx, |this, cx| {
                        this.banner_reveal = t;
                        // Only the hero shows the banner: repaint just this pane, and only then.
                        if this.hero_shown() {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }
        });
    }

    /// Without Gentle Shell's `reload_credentials`, new credentials only
    /// reach a backend through a fresh runtime: restart the tab, resuming its
    /// conversation (mid-turn, once the turn ends). A tab not started yet
    /// picks them up when it starts. Packages and the Claude bridge's plan
    /// always need this restart.
    pub fn reload_models(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A session asleep has no agent to reload: the one its next wake
        // starts reads the settings as they are then.
        if !self.backend.started || self.asleep {
            return;
        }
        // Another agent reads none of Gentle Shell's, but lists its models.
        if self.agent.is_some() {
            self.refresh_models(cx);
            return;
        }
        let waiting = language::text(cx, "session.lifecycle.reload_models");
        self.restart_when_idle(&waiting, window, cx);
    }

    /// A sign-in was saved (or removed): when this tab's Gentle Shell
    /// advertises `reload_credentials`, it refreshes its model registry in
    /// place (offline, mid-turn too) and the tab keeps running; otherwise,
    /// or if that reload fails, the tab restarts as before.
    pub fn reload_credentials(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.backend.started
            && self.read_support(DesktopMethod::ReloadCredentials) == ReadSupport::Rpc
            && let Ok(ticket) = self.read(ReadRequest::ReloadCredentials, cx)
        {
            self.credentials_reload = Some(ticket);
            return;
        }
        self.reload_models(window, cx);
    }

    /// The `reload_credentials` answer, once it arrived: a reloaded
    /// registry re-reads the models it now offers; a failure restarts the
    /// tab. A replaced backend read the credentials when it started.
    pub(super) fn settle_credentials(&mut self, cx: &mut Context<Self>) {
        let Some(ticket) = self.credentials_reload else {
            return;
        };
        let Some(outcome) = self.take_read(ticket) else {
            return;
        };
        self.credentials_reload = None;
        match credentials_settled(&outcome) {
            Settled::Reloaded => self.refresh_models(cx),
            Settled::Restarted => {}
            Settled::Restart => {
                self.in_window(cx, |this, window, cx| this.reload_models(window, cx))
            }
        }
    }

    /// The model picker opened: the agent reads its `models.json` again, as
    /// Pi's own `/model` does, and the list follows. Until then, and with an
    /// agent that can't, the picker shows the last list.
    pub(super) fn want_models_reload(&mut self, cx: &mut Context<Self>) {
        match &mut self.models.reload {
            ModelsReload::Asked { again, .. } => *again = true,
            reload => *reload = ModelsReload::Wanted,
        }
        self.sync_models_reload(cx);
    }

    /// Ask for the reload the open picker wants, once the agent seems idle.
    /// Pi rebuilds its providers from the file: a turn whose provider was
    /// renamed there would fail at its next request, and another client's can
    /// start unseen. So only the command of the app's extension is asked,
    /// which looks and reads in the agent itself; never `reload_credentials`,
    /// which reads in a turn too.
    pub(super) fn sync_models_reload(&mut self, cx: &mut Context<Self>) {
        if self.models.reload != ModelsReload::Wanted || !self.asks_on_its_own() {
            return;
        }
        if !self.live.model_picker {
            self.models.reload = ModelsReload::Idle;
            return;
        }
        // Until this agent listed its commands they are the last one's, and
        // one without the command would take it for a message.
        if self.busy() || self.usage.compacting || self.desktop.step() == Step::Idle {
            return;
        }
        let command = RELOAD_MODELS.trim_start_matches('/');
        if !self.commands.iter().any(|(name, _)| name == command) {
            self.models.reload = ModelsReload::Idle;
            return;
        }
        let id = RandomState::new().hash_one(());
        self.models.reload = ModelsReload::Asked { id, again: false };
        // Its widget says how it went.
        self.run_extension_command(
            format!("{RELOAD_MODELS} {id}"),
            cx,
            move |result, this, cx| {
                if result.is_err() {
                    this.models_reload_answered(id, "failed", cx);
                }
            },
        );
    }

    /// What the agent said of the reload `id`: read the list again. One that
    /// failed leaves the list as it was, and the tab running. A `busy` agent
    /// is asked again: at the end of the turn, or shortly if the tab sees none.
    pub(super) fn models_reload_answered(&mut self, id: u64, result: &str, cx: &mut Context<Self>) {
        let asked = move |this: &Self| match this.models.reload {
            ModelsReload::Asked { id: asked, again } if asked == id => Some(again),
            _ => None,
        };
        let Some(again) = asked(self) else {
            return;
        };
        if result == "busy" {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(UNSEEN_TURN_CHECK).await;
                let _ = this.update(cx, |this, cx| {
                    if asked(this).is_some() {
                        this.models.reload = ModelsReload::Wanted;
                        this.sync_models_reload(cx);
                    }
                });
            })
            .detach();
            return;
        }
        self.models.reload = match again {
            true => ModelsReload::Wanted,
            false => ModelsReload::Idle,
        };
        if result == "reloaded" {
            self.refresh_models(cx);
        }
    }

    /// Start again a tab whose backend never came up (gentle-shell missing
    /// or broken, then fixed by onboarding; its folder back). Running and
    /// unstarted tabs are left alone; a backend that exited before any
    /// conversation counts.
    pub fn retry_start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let never_ran = match &self.backend.status {
            BackendStatus::Failed(_) | BackendStatus::FolderMissing => true,
            BackendStatus::Exited(_) => {
                self.transcript.items.is_empty()
                    || matches!(self.backend.preload, Preload::Shown(_))
            }
            BackendStatus::Starting | BackendStatus::Ready(_) => false,
        };
        if self.backend.started && never_ran {
            self.attach_served = self.follows_again(cx);
            self.start_unshown(window, cx);
        }
    }

    /// The next start has to bring a new agent (a setting or its version
    /// changed), not only follow the one that runs. A session another tab
    /// follows isn't this one's to restart, and one whose file isn't known
    /// here would come back empty. One not followed yet is followed first,
    /// and restarted once idle (`apply_batch`): only then is it known which
    /// conversation it is on, and whether a turn runs. Whether to start now.
    pub(super) fn needs_new_agent(&mut self) -> bool {
        let following = self.awaiting_workspace_snapshot && self.backend.is_ready();
        if following || self.attach_served && self.refused_session.is_none() {
            self.backend.restart_pending = true;
        } else if self.refused_session.is_none() && self.conversation_file().is_some() {
            self.attach_served = false;
            self.owes_new_agent = true;
        }
        !following
    }

    /// Start a tab that shows nothing yet again: on the conversation its last
    /// start was to resume, or on a new one when there was none.
    fn start_unshown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.backend.wanted_session.is_some() {
            self.restart_backend(window, cx);
        } else {
            self.start(window, cx);
        }
    }

    /// Whether the next start only follows the tab's server session: this
    /// machine's server still runs it, or the last start was to follow it and
    /// never got there, or the tab knows nothing else of its conversation.
    /// Restarting its agent would end its jobs and helpers, so only a tab
    /// that is owed a new one does.
    fn follows_again(&self, cx: &App) -> bool {
        let served = crate::features::remote::serves(self.served.as_deref(), cx);
        let only = self.served.is_some() && self.conversation_file().is_none();
        let follows = self.attach_served || only;
        !self.owes_new_agent && (served || follows && !self.listed_failed(cx))
    }

    /// A start that failed, tried again on a session its server lists as
    /// ended: a new agent is asked for, not to follow it. The file it is
    /// listed with, which the server doesn't open by itself, is the tab's when
    /// it knows no other. `None` when it isn't so, or the tab was moved to
    /// another folder, which takes no conversation along.
    fn restarts_ended(&mut self, cx: &App) -> Option<Option<PathBuf>> {
        if self.owes_new_agent || !self.listed_failed(cx) {
            return None;
        }
        self.attach_served = false;
        self.backend.restart_pending = false;
        self.backend.restart_spares_work = false;
        let file = listed_file(self.served.as_deref(), cx);
        if self.backend.wanted_session.is_none() {
            self.backend.launching_session = file.clone();
            self.backend.wanted_session = file.clone();
        }
        Some(file)
    }

    /// The "stopped" card's Restart: a backend that exited or could not
    /// start comes back on the tab's conversation. The composer is disabled
    /// while there's no backend, so this is the way back short of closing
    /// the tab.
    pub(super) fn restart_stopped(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(
            self.backend.status,
            BackendStatus::Exited(_) | BackendStatus::Failed(_)
        ) {
            // Followed again on a fresh snapshot, when it can be.
            self.attach_served = self.follows_again(cx);
            self.restart_backend(window, cx);
        }
    }

    /// Restart the backend in another folder; the conversation starts fresh,
    /// and a message that waited for the old one comes back. A tab that follows
    /// another machine's session goes on with it.
    pub fn change_cwd(&mut self, cwd: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.remote.is_none() {
            self.give_back_moved(cx);
            self.renew_diagrams();
            self.session_file = None;
        }
        self.leave_library(cx);
        self.paths = std::sync::Arc::new(super::view::PathLookup::new(cwd.clone()));
        self.cwd = cwd;
        // A conversation still waiting to be resumed belongs to the old folder.
        self.backend.pending_session = None;
        self.backend.launching_session = None;
        self.restored_title = None;
        self.genui.close_windows(cx);
        // Nor is its server session followed there: it starts again.
        self.attach_served = false;
        self.owes_new_agent = true;
        self.served_file = None;
        if self.backend.started {
            self.start(window, cx);
        } else {
            self.sync_chrome(cx);
        }
    }

    /// Gentle Shell was updated on disk: run this tab on the new version,
    /// keeping its conversation (the session file is resumed on the new
    /// backend). A tab in the middle of a turn switches when the turn ends.
    pub fn restart_for_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A tab not started yet starts on the new version anyway, and one
        // asleep has no agent to move: its next wake starts the new one. The
        // update isn't another agent's.
        if !self.backend.started || self.asleep || self.agent.is_some() {
            return;
        }
        let waiting = language::text(cx, "session.lifecycle.updated");
        self.restart_when_idle(&waiting, window, cx);
    }

    /// The backend this tab runs on, its folder and the Gentle Shell version
    /// it started with, while it runs and isn't about to restart anyway.
    pub fn running_shell(&self) -> Option<(gentle_core::backend::Backend, PathBuf, String)> {
        if !self.backend.is_ready() || self.backend.restart_pending {
            return None;
        }
        Some((
            self.runs_on.clone()?,
            self.cwd.clone(),
            self.backend.version.clone()?,
        ))
    }

    /// Gentle Shell was updated outside the app: restart onto the installed
    /// version, as [`Self::restart_for_update`], if this tab still runs
    /// `version` (it may have restarted since it was offered).
    pub fn restart_if_runs(&mut self, version: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .running_shell()
            .is_some_and(|(_, _, running)| running == version)
        {
            self.restart_for_update(window, cx);
        }
    }

    /// Say what the check of a WSL distro's Engram port found before this
    /// tab's agent started ([`crate::features::backend::engram`]).
    pub(super) fn engram_notice(
        &mut self,
        notice: crate::features::backend::engram::Notice,
        cx: &mut Context<Self>,
    ) {
        use crate::features::backend::engram::{self, Notice};
        use gentle_core::backend::Backend;
        use gentle_core::engram_port::Source;
        let text = |cx: &Context<Self>, key: &'static str| language::text(cx, key);
        let environment = |cx: &Context<Self>, distro: &str| {
            Backend::Wsl {
                distro: distro.to_string(),
            }
            .label_text(&|key| language::text(cx, key))
        };
        let tab = cx.entity().downgrade();
        let note = match notice {
            Notice::Moved {
                distro,
                taken,
                port,
            } => {
                let title = text(cx, "session.lifecycle.engram_title")
                    .replace("{environment}", &environment(cx, &distro));
                let message = text(cx, "session.lifecycle.engram_moved")
                    .replace("{taken}", &taken.to_string())
                    .replace("{port}", &port.to_string());
                let open = text(cx, "session.lifecycle.engram_open_settings");
                Notification::info(message)
                    .title(title)
                    .action(move |_, _, cx| {
                        let tab = tab.clone();
                        Button::new("engram-port-settings")
                            .label(open.clone())
                            .on_click(cx.listener(move |note, _, window, cx| {
                                let _ = tab
                                    .update(cx, |_, cx| cx.emit(super::SessionEvent::OpenRunsOn));
                                note.dismiss(window, cx);
                            }))
                    })
            }
            Notice::Taken {
                distro,
                taken,
                source,
                free,
            } => {
                let key = match source {
                    Source::Managed => "session.lifecycle.engram_taken_managed",
                    Source::Url => "session.lifecycle.engram_taken_url",
                    Source::Port => "session.lifecycle.engram_taken_port",
                    Source::Chosen => "session.lifecycle.engram_taken_chosen",
                    Source::Bundled => "session.lifecycle.engram_taken_bundled",
                };
                let title = text(cx, "session.lifecycle.engram_title_blocked")
                    .replace("{environment}", &environment(cx, &distro));
                let message = text(cx, key).replace("{taken}", &taken.to_string());
                let note = Notification::warning(message).title(title).autohide(false);
                match free {
                    None => note,
                    Some(free) => {
                        let label = text(cx, "session.lifecycle.engram_use_free")
                            .replace("{port}", &free.to_string());
                        let backend = Backend::Wsl { distro };
                        note.action(move |_, _, cx| {
                            let (tab, backend) = (tab.clone(), backend.clone());
                            Button::new("engram-port-use-free")
                                .primary()
                                .label(label.clone())
                                .on_click(cx.listener(move |note, _, window, cx| {
                                    engram::keep_chosen(&backend, free);
                                    let _ = tab.update(cx, |this, cx| this.reload(cx));
                                    note.dismiss(window, cx);
                                }))
                        })
                    }
                }
            }
        };
        self.in_window(cx, move |_, window, cx| window.push_notification(note, cx));
    }

    /// `/reload`: a fresh backend on the same conversation (picks up new
    /// extensions and settings); mid-turn it waits for the turn to end. Asked
    /// by hand, it doesn't wait for the work left in the background.
    pub(super) fn reload(&mut self, cx: &mut Context<Self>) {
        self.backend.restart_spares_work = false;
        if self.under_way() {
            self.backend.restart_pending = true;
            let note = language::text(cx, "session.lifecycle.reload");
            self.note(note, cx);
            return;
        }
        if self.needs_new_agent() {
            self.in_window(cx, |this, window, cx| this.restart_backend(window, cx));
        }
    }

    /// Switch this session to `mode`. When the backend offers
    /// `set_permission_mode`, the picker's selection is the consent and the
    /// request switches the live session over RPC (`persist: true`); the
    /// confirmed state moves only when the server answers, and a successful
    /// switch never writes the default file or restarts. A Shell without the
    /// method keeps the legacy path below.
    pub(super) fn choose_mode(
        &mut self,
        mode: gentle_core::gentle_state::PermissionMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let wire_mode = super::to_desktop_mode(mode);
        let applied =
            self.permission
                .set_permission_mode(self.desktop.session(), wire_mode, Some(true));
        match mode_action(applied.report.as_ref()) {
            ModeAction::Legacy if !self.is_remote() && self.agent.is_none() => {
                self.legacy_choose_mode(mode, window, cx)
            }
            _ => self.apply_permission(applied, cx),
        }
    }

    /// The legacy mode switch: save `mode` as the default and restart the
    /// backend on the same conversation (mid-turn, once the turn ends). New
    /// sessions start in it too. Used only when Gentle Desktop cannot switch
    /// the live session over RPC.
    fn legacy_choose_mode(
        &mut self,
        mode: gentle_core::gentle_state::PermissionMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let config = pi_rpc::resolve_homes().config;
        if let Err(error) = crate::shared::gentle_state::save_default_mode(&config, mode) {
            let note = language::text(cx, "session.lifecycle.mode_not_saved");
            self.transcript
                .notice(NoticeLevel::Error, format!("{note} {error}"));
            cx.notify();
            return;
        }
        self.default_mode = Some(mode);
        if self.mode == Some(mode) {
            cx.notify();
            return;
        }
        if !self.backend.started {
            // A tab not started yet starts in the saved mode anyway.
        } else {
            let waiting = mode_switch(cx, mode);
            self.restart_when_idle(&waiting, window, cx);
        }
        let mode_now = language::text(cx, "session.lifecycle.mode_now");
        let mode_name = language::text(cx, mode.label_key());
        window.push_notification(Notification::info(format!("{mode_now} {mode_name}")), cx);
        cx.notify();
    }

    /// A server that advertised `set_permission_mode` answered
    /// `unsupported_method`. Keep the legacy save+restart behavior once, but
    /// defer the restart through `restart_pending` so the batch that delivered
    /// the response finishes against the backend being replaced.
    pub(super) fn legacy_choose_mode_deferred(
        &mut self,
        mode: gentle_core::gentle_state::PermissionMode,
        cx: &mut Context<Self>,
    ) {
        let config = pi_rpc::resolve_homes().config;
        if let Err(error) = crate::shared::gentle_state::save_default_mode(&config, mode) {
            let note = language::text(cx, "session.lifecycle.mode_not_saved");
            self.transcript
                .notice(NoticeLevel::Error, format!("{note} {error}"));
            cx.notify();
            return;
        }
        self.default_mode = Some(mode);
        if self.mode == Some(mode) || !self.backend.started {
            cx.notify();
            return;
        }
        self.backend.restart_pending = true;
        self.wait_for_work(cx);
        let waiting = mode_switch(cx, mode);
        self.transcript.notice(NoticeLevel::Info, waiting);
        cx.notify();
    }

    /// A setting changed: restart the backend on the same conversation now,
    /// or, with something under way or work left in the background, once that
    /// is over (`waiting` tells the user).
    fn restart_when_idle(&mut self, waiting: &str, window: &mut Window, cx: &mut Context<Self>) {
        // One asked by hand doesn't start to wait for more.
        let by_hand = self.backend.restart_pending && !self.backend.restart_spares_work;
        self.backend.work_silence = Duration::ZERO;
        if self.under_way() || self.works_behind() {
            self.backend.restart_pending = true;
            // A tab with nothing said yet keeps its welcome.
            if self.under_way() || !self.transcript.items.is_empty() {
                self.transcript.notice(NoticeLevel::Info, waiting.into());
            }
            cx.notify();
        } else if self.needs_new_agent() {
            if self.transcript.items.is_empty() {
                self.start_unshown(window, cx);
            } else {
                self.restart_backend(window, cx);
            }
        }
        if self.backend.restart_pending && !by_hand {
            self.wait_for_work(cx);
        }
    }

    /// The restart due waits for the work left behind too. No event may tell
    /// that it is over, so it is looked at every [`WORK_POLL`] meanwhile.
    fn wait_for_work(&mut self, cx: &mut Context<Self>) {
        self.backend.restart_spares_work = true;
        self.backend.work_silence = Duration::ZERO;
        let mut told = self.backend.work_told;
        self._work_wait = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(WORK_POLL).await;
                crate::shared::diagnostics::tick();
                let waits = this.update(cx, |this, cx| {
                    let backend = &mut this.backend;
                    if !backend.restart_pending || !backend.restart_spares_work {
                        return false;
                    }
                    if std::mem::replace(&mut told, backend.work_told) == backend.work_told {
                        backend.work_silence += WORK_POLL;
                    } else {
                        backend.work_silence = Duration::ZERO;
                    }
                    this.restart_once_idle(cx);
                    true
                });
                if !waits.unwrap_or(false) {
                    return;
                }
            }
        });
    }

    pub(super) fn restart_backend(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A start still in flight, or that failed, is tried again on the
        // conversation it was to resume. Another machine's session is only
        // followed: its file isn't here.
        if self.remote.is_none() {
            self.backend.pending_session = self.conversation_file();
        }
        self.start(window, cx);
    }

    /// Ask the backend to stop, without waiting for it; whether one was
    /// running. The app quits with this, before any tab is released.
    pub fn shutdown_backend(&self) -> bool {
        let BackendStatus::Ready(link) = &self.backend.status else {
            return false;
        };
        link.shutdown(Duration::from_secs(3));
        true
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.waits_for_setup(cx) {
            self.start_after_setup(window, cx);
            return;
        }
        // The start that follows attaches to its server's session, or asks
        // its server to restart it, and either wakes a session asleep: the
        // tab is awake from here on, and its server lists it so right after.
        self.asleep = false;
        self.waking = None;
        // Only following its session brings no new agent: one is still due.
        self.backend.restart_pending &= self.attach_served;
        self.backend.restart_spares_work &= self.backend.restart_pending;
        self.backend.after_setup = false;
        self._after_setup = Task::ready(());
        self.shutdown_backend();
        // A process of the tab's own ends here; a server's session is
        // attached again, and its snapshot tells what it got.
        if self.process().is_some() {
            self.give_back_held(cx);
        }
        self.shown_attachment = None;
        self.backend.started = true;
        let failed = matches!(self.backend.status, BackendStatus::Failed(_));
        self.backend.status = BackendStatus::Starting;
        self.backend.launching_session = None;
        self.backend.opening = false;
        self.identity.backend_gone();
        let wanted = self.backend.pending_session.as_ref();
        self.backend.wanted_session = wanted.or(self.served_file.as_ref()).cloned();
        self.history.clear();
        self.awaiting_workspace_snapshot = false;
        self.reconnecting = false;
        self.backend.stderr.clear();
        #[cfg(test)]
        if let Some(inert) = cx.try_global::<super::InertTestBackend>() {
            inert.0.set(inert.0.get() + 1);
            return;
        }
        // Asked again of the new backend: until it answers, the tab runs no
        // known version.
        self.backend.version = None;
        self.backend.startup = crate::features::diagnostics::StartupClock::start();
        self.models.loaded = false;
        self.models.reload = ModelsReload::Idle;
        // This tab now has a backend of its own to ask: the previous one's
        // Desktop answers and event numbering are gone.
        self.desktop.reset();
        self.voice_detach();
        self.permission.reset(self.desktop.session());
        self.transcript = Transcript::default();
        self.markdown.clear();
        self.expanded.clear();
        self.live = view::Live::default();
        self.active_shell = None;
        self.extension.dialogs.clear();
        self.extension.asked_before.clear();
        self.extension.statuses.clear();
        self.extension.widgets.clear();
        self.activity.agents = None;
        self.activity.run_agents = Default::default();
        self.activity.jobs.clear();
        self.activity.job_commands.clear();
        self.activity.phase = None;
        self.todo.apply(Vec::new());
        self.session_name = None;
        self.title = None;
        self.capture = None;
        self.usage.compacting = false;
        self.usage.reset_context();
        self.fork_pending = false;
        self.set_model_default(None, cx);
        if self.remote.is_some() {
            self.follow_remote(window, cx);
            return;
        }
        // A folder that's gone starts nothing: spawning there would blame
        // the launcher. The tab says so and keeps the conversation it would
        // resume for when the folder is back, never resuming it elsewhere.
        if !self.cwd.is_dir() {
            self.backend.status = BackendStatus::FolderMissing;
            self.give_back_held(cx);
            self.models.provisional = Provisional::Off;
            self._provisional = Task::ready(());
            // The replaced backend's events (its exit) no longer reach the tab.
            self._io = Task::ready(());
            self.sync_chrome(cx);
            cx.notify();
            return;
        }
        self.refresh_git(cx);
        self.read_provisional_model(cx);
        let cwd = self.cwd.clone();
        // A conversation to open goes in at launch (`--session`), not by
        // `switch_session` after: Gentle Shell treats the launch session as
        // fresh, so it starts in the saved permission mode, while a switched
        // one starts in Normal.
        let resume = self.backend.pending_session.take();
        // A session of this machine's server shows its file while it wakes,
        // and is resumed from it only when it no longer runs there.
        let mut resume = resume.or(self.served_file.take());
        let mut launched = resume.clone();
        // One known to have had messages is lost when its file isn't there.
        let had_messages = self.had_messages.clone();
        // Of another, saved by an older version or never written, only the
        // folders tell. A conversation gets its path before its first message,
        // and its file and its project's folder with it: neither missing says
        // it is lost, nor does a title, which a renamed tab has before any
        // message. The folder that holds every project's is there from the
        // first one: when it is gone too, as with a disk not connected, a
        // conversation with a title (a canvas saves none) is said instead of
        // opened empty.
        let titled = self.restored_title.is_some() || self.canvas.is_some();
        self.backend.launching_session = launched.clone();
        match launched.as_ref() {
            Some(path) => self.preload_session(path.clone(), cx),
            None => {
                self.backend.preload = Preload::Off;
                self._preload = Task::ready(());
            }
        }
        // Agent UI: the extension loads in the app's mode (a change made
        // while it starts is sent once it is ready).
        let genui_mode = crate::features::genui::mode::mode(cx);
        // Where agents' pages go, as chosen now: a change applies to the tabs
        // started (or restarted) after it.
        let env: Vec<(String, String)> = [crate::features::genui::mode::launch_env(genui_mode)]
            .into_iter()
            .chain(gentle_core::web_browsers::design_launch_env(
                crate::features::browser::external::agent_pages(cx),
                crate::platform::display::window()
                    == gentle_core::display_server::DisplayServer::Wayland,
            ))
            .collect();
        let canvas = self.canvas.clone();
        // The backend chosen when the tab first started: a restart resumes
        // its conversation there, wherever new tabs go now.
        let runs_on = self.runs_on.clone();
        // Kept until it is followed: a retry has to follow it too.
        let mut attach = self.attach_served;
        let refused = self.refused_session.clone().filter(|_| attach);
        let agent = self.agent;
        let served = self.served.clone();
        let title = cwd
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| cwd.display().to_string());
        let folder = cwd.to_string_lossy().into_owned();
        self._io = cx.spawn_in(window, async move |this, cx| {
            let (runs_on, cwd) = match runs_on {
                Some(runs_on) => (runs_on, cwd),
                None => {
                    cx.background_executor()
                        .spawn(async move { (crate::features::backend::for_tab(&cwd), cwd) })
                        .await
                }
            };
            // This computer's agents run in its server, so they outlive the
            // app, and never in the app: a tab whose server is down says
            // why, and its Try again asks the server again. A WSL distro or
            // a container runs its agent from the app, as before.
            let here = matches!(runs_on, gentle_core::backend::Backend::Local);
            if here && let Err(why) = this_machine_up(&this, cx).await {
                let _ = this.update(cx, |this, cx| {
                    this.backend.status = BackendStatus::Failed(why);
                    this.give_back_held(cx);
                    this.backend.launching_session = None;
                    this.sync_chrome(cx);
                    cx.notify();
                });
                return;
            }
            if here && failed {
                // Its agent ended meanwhile: followed, it would only be
                // refused. Asked now, when the list is known.
                let ended = this.update(cx, |this, cx| this.restarts_ended(cx));
                if let Ok(Some(file)) = ended {
                    attach = false;
                    if resume.is_none() {
                        resume = file;
                        launched = resume.clone();
                    }
                }
            }
            let built = cx
                .background_executor()
                .spawn(async move {
                    // The canvas this agent works on: its extension's tools.
                    let files: Vec<(String, &std::path::Path)> = canvas
                        .as_deref()
                        .map(|file| (crate::features::canvas::AGENT_ENV.to_string(), file))
                        .into_iter()
                        .collect();
                    // A WSL distro's Engram on a port no other installation
                    // holds (asked before the distro's first agent).
                    let mut env = env;
                    env.extend(crate::features::backend::engram::launch_env(&runs_on));
                    // Another agent is its server's to find and start.
                    let spec = match agent {
                        Some(_) => None,
                        None => Some(crate::features::backend::launch_spec(
                            &runs_on, &cwd, &env, &files,
                        )?),
                    };
                    let resolved = std::time::Instant::now();
                    // A conversation listed from this computer's view of the
                    // backend's home reads there as the backend's path.
                    // The mark counts for any backend: the file was seen from
                    // here. The folders are only this computer's own agents'.
                    let (there, missing) = match resume.clone() {
                        Some(file) if file.exists() => (Some(file), None),
                        Some(file) => {
                            let mut folders = file.ancestors().skip(1).take(2);
                            let lost = had_messages.as_ref() == Some(&file)
                                || here && titled && !folders.any(|path| path.exists());
                            (None, lost.then_some(file))
                        }
                        None => (None, None),
                    };
                    let resume = resume.map(|path| {
                        let path = path.to_string_lossy();
                        runs_on.path(&path).unwrap_or_else(|| path.into_owned())
                    });
                    // What this machine's server adds to its own launch for
                    // the tab.
                    let launch = here.then(|| served_launch(&env, &files));
                    anyhow::Ok((spec, runs_on, resume, (there, missing), resolved, launch))
                })
                .await;
            let (spec, runs_on, resume, (there, missing), resolved, launch) = match built {
                Ok(built) => built,
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        this.backend.status = BackendStatus::Failed(format!("{error:#}"));
                        this.give_back_held(cx);
                        this.backend.launching_session = None;
                        this.sync_chrome(cx);
                        cx.notify();
                    });
                    return;
                }
            };
            if let Some(file) = there {
                let _ = this.update(cx, |this, cx| this.saw_messages(file, cx));
            }
            let notices = crate::features::backend::engram::take_notices();
            if !notices.is_empty() {
                let _ = this.update(cx, |this, cx| {
                    for notice in notices {
                        this.engram_notice(notice, cx);
                    }
                });
            }
            let started = match launch {
                Some(launch) => {
                    let asked = this.update(cx, |this, cx| {
                        // Gone on with another conversation, a session that
                        // was refused isn't this tab's: a session file's name
                        // is unique.
                        let refused = refused.filter(|id| {
                            let at = listed_file(Some(id.as_str()), cx).zip(launched.as_ref());
                            at.is_none_or(|(at, wanted)| at.file_name() == wanted.file_name())
                        });
                        let served = refused.or(served);
                        // Saved without its file, it has the one its server
                        // lists it with.
                        if attach && launched.is_none() {
                            launched = listed_file(served.as_deref(), cx);
                            this.backend.launching_session = launched.clone();
                            this.backend.wanted_session = launched.clone();
                        }
                        let has = |of: &dyn Fn(&crate::features::remote::Machine, &str) -> bool| {
                            this_server(cx)
                                .zip(served.as_deref())
                                .is_some_and(|(m, id)| of(m, id))
                        };
                        if let Some(file) = missing
                            && !(attach && has(&|server, id| server.runs(id, &file)))
                        {
                            // Its server would start it without the file: once
                            // that is back, it is what opens.
                            this.follow_served(None);
                            return Err(file_missing(&file, cx));
                        }
                        if attach
                            && served.is_some()
                            && resume.is_none()
                            && !has(&|server, id| server.has_session(id))
                        {
                            return Err(language::text(cx, "session.lifecycle.session_missing"));
                        }
                        let resume = resume.as_deref();
                        this.open_here(served.as_deref(), attach, &folder, &launch, resume, cx)
                            .map_err(|why| local_agent_error(ServerTrouble::Down(&why)))
                    });
                    let started = match asked {
                        Err(_) => return,
                        Ok(Err(why)) => Err(why),
                        Ok(Ok(answer)) => match answer.recv().await {
                            Ok(started) => started
                                .map_err(|why| local_agent_error(ServerTrouble::Refused(&why))),
                            Err(_) => Err(local_agent_error(ServerTrouble::Down(
                                "its connection closed",
                            ))),
                        },
                    };
                    let id = match started {
                        Ok(id) => id,
                        Err(why) => {
                            let _ = this.update(cx, |this, cx| {
                                this.backend.status = BackendStatus::Failed(why);
                                this.give_back_held(cx);
                                this.backend.launching_session = None;
                                this.sync_chrome(cx);
                                cx.notify();
                            });
                            return;
                        }
                    };
                    let followed = this.update(cx, |this, cx| {
                        this.backend.opening = false;
                        let followed = crate::features::remote::follow(
                            &crate::features::remote::SessionRef {
                                machine: gentle_core::remote_machines::THIS_MACHINE.into(),
                                machine_name: "This machine".into(),
                                session: id.clone(),
                                title,
                            },
                            cx,
                        );
                        // Refused, it is another tab's: closing this one
                        // must not end it, and trying again only follows it.
                        this.attach_served = followed.is_err();
                        this.owes_new_agent = false;
                        (this.served, this.refused_session) = match &followed {
                            Ok(_) => (Some(id), None),
                            Err(_) => (None, Some(id)),
                        };
                        followed
                    });
                    match followed {
                        Err(_) => return,
                        Ok(followed) => followed
                            .map(|(session, rx)| (Link::Remote(session), rx))
                            .map_err(anyhow::Error::msg),
                    }
                }
                // Its agent would start another one in its place.
                None if let Some(file) = &missing => {
                    match this.update(cx, |_, cx| file_missing(file, cx)) {
                        Ok(why) => Err(anyhow::Error::msg(why)),
                        Err(_) => return,
                    }
                }
                None => {
                    // Only a WSL distro's or a container's agent comes here,
                    // which is always Gentle Shell.
                    let Some(mut spec) = spec.clone() else {
                        return;
                    };
                    if let Some(path) = &resume {
                        spec.args.push("--session".into());
                        spec.args.push(path.clone());
                    }
                    let spec = direct_agent_spec(&spec);
                    cx.background_executor()
                        .spawn(async move { PiProcess::spawn(&spec) })
                        .await
                        .map(|(process, rx)| (Link::Local(process), rx))
                }
            };
            let (link, rx) = match started {
                Ok(started) => started,
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        this.backend.status = BackendStatus::Failed(format!("{error:#}"));
                        this.give_back_held(cx);
                        this.backend.launching_session = None;
                        this.sync_chrome(cx);
                        cx.notify();
                    });
                    return;
                }
            };
            let spawned_at = std::time::Instant::now();
            // The version is only shown: asked while the backend boots, not
            // before (`--version` is a cold Node start).
            let probe = {
                let runs_on = runs_on.clone();
                cx.background_executor()
                    .spawn(async move { crate::features::backend::shell_version(&runs_on, &spec?) })
            };
            let ok = this.update(cx, |this, cx| {
                // An agent of its own is a new one, and follows no session.
                if matches!(link, Link::Local(_)) {
                    this.attach_served = false;
                    this.backend.restart_pending = false;
                }
                this.backend.status = BackendStatus::Ready(link);
                this.backend.startup.spawned(resolved, spawned_at);
                this.runs_on = Some(runs_on);
                this.genui_mode = genui_mode;
                if let Some(path) = launched {
                    this.session_file = Some(path);
                }
                this.backend.launching_session = None;
                this.workspace_linked(cx);
                cx.notify();
            });
            if ok.is_err() {
                return;
            }
            // Owned by this task: a tab closed or restarted first never
            // gets the old backend's version.
            let version = {
                let (this, mut cx) = (this.clone(), cx.clone());
                async move {
                    let version = probe.await;
                    let _ = this.update(&mut cx, |this, cx| {
                        this.backend.version = version;
                        cx.notify();
                    });
                }
            };
            smol::future::zip(version, apply_incoming(&this, &rx, cx)).await;
        });
        self.sync_chrome(cx);
        cx.notify();
    }

    /// Ask this computer's server for its agent
    /// ([`crate::features::remote::start_here`]).
    pub(crate) fn open_here(
        &mut self,
        served: Option<&str>,
        attach: bool,
        folder: &str,
        launch: &pi_rpc::remote::relay::Launch,
        resume: Option<&str>,
        cx: &mut App,
    ) -> Result<async_channel::Receiver<Result<String, String>>, String> {
        let asked = crate::features::remote::start_here(served, attach, folder, launch, resume, cx);
        self.backend.opening = asked.is_ok();
        asked
    }

    /// Whether its agent may already run in this computer's server, in a
    /// session not known here yet: nobody could end it there.
    pub(crate) fn opening_here(&self) -> bool {
        self.backend.opening && matches!(self.backend.status, BackendStatus::Starting)
    }

    pub(super) fn workspace_linked(&mut self, cx: &mut Context<Self>) {
        // The server already asked for state and messages. A loss before
        // its snapshot would fail any requests we sent now, including a
        // queued prompt or switch, even if the attachment later recovers.
        if matches!(self.backend.status, BackendStatus::Ready(Link::Remote(_))) {
            self.awaiting_workspace_snapshot = true;
            self.remote_shown = None;
            return;
        }
        self.sync_genui_mode(cx);
        self.refresh_state(cx);
        let waiting = self.backend.pending_prompt.as_ref();
        if waiting.is_some_and(|message| !message.attached.images.is_empty()) {
            // The state asked for says whether its model takes them, and then
            // the message goes.
            self.open_pending_session(cx);
        } else {
            self.run_pending_actions(cx);
        }
    }

    fn open_pending_session(&mut self, cx: &mut Context<Self>) {
        // Kept until the switch lands, so the window saves this
        // path rather than the blank session it replaces.
        if let Some(path) = self.backend.pending_session.clone() {
            self.open_session(path, cx);
        }
    }

    pub(super) fn run_pending_actions(&mut self, cx: &mut Context<Self>) {
        self.open_pending_session(cx);
        self.run_pending_prompt(cx);
    }

    /// Send the message that waits, now that its agent can get it. Its files
    /// are looked for first, off the UI thread, and it goes on waiting. So does
    /// one with images while a session is resumed: its model decides, and its
    /// state, asked for then, comes here again.
    pub(super) fn run_pending_prompt(&mut self, cx: &mut Context<Self>) {
        let Some(message) = &self.backend.pending_prompt else {
            return;
        };
        if !message.attached.images.is_empty() && self.backend.pending_session.is_some() {
            return;
        }
        let (id, files) = (message.id, message.attached.files.clone());
        if files.is_empty() {
            self.deliver(id, None, cx);
            return;
        }
        let check = cx
            .background_executor()
            .spawn(async move { attachments::missing_files(&files, |path| path.is_file()) });
        cx.spawn(async move |this, cx| {
            let gone = check.await;
            let _ = this.update(cx, |this, cx| {
                // Lost meanwhile, it goes once it is back.
                let lost = this.awaiting_workspace_snapshot || this.reconnecting;
                if this.stopped() {
                    let why = language::text(cx, "command_center.refused.stopped");
                    this.deliver(id, Some(why), cx);
                } else if this.link().is_some() && !lost {
                    this.deliver(id, gone, cx);
                }
            });
        })
        .detach();
    }

    /// Send the message `id`, if it is still the one that waits. It goes back
    /// when `not` says why it can't, when the tab went on to another
    /// conversation than the one it is for, and when it is unfit for the agent
    /// now that it is known. While an edit of a queued message waits it stays:
    /// it goes behind those queued again, once the edit ends. While the turn is
    /// being stopped too: the stop would take it along.
    pub(super) fn deliver(&mut self, id: u64, not: Option<String>, cx: &mut Context<Self>) {
        if not.is_none() && (self.edit_waiting() || self.live.stopping.is_some()) {
            return;
        }
        let moved = self.conversation() != self.backend.prompt_for;
        let waiting = &mut self.backend.pending_prompt;
        let Some(message) = waiting.take_if(|message| message.id == id) else {
            return;
        };
        let moved = moved.then(|| language::text(cx, "command_center.moved"));
        match not.or(moved).or_else(|| self.unfit(&message, cx)) {
            Some(why) => cx.emit(SessionEvent::Settled {
                message,
                refused: Some(Refused::Unfit(why)),
            }),
            None => self.run_from_outside(message, cx),
        }
        cx.notify();
    }

    /// Give back the message that waits: its conversation isn't the tab's now.
    pub(super) fn give_back_moved(&mut self, cx: &mut Context<Self>) {
        if let Some(message) = &self.backend.pending_prompt {
            let (id, why) = (message.id, language::text(cx, "command_center.moved"));
            self.deliver(id, Some(why), cx);
        }
    }

    /// Follow the other machine's session instead of starting a backend:
    /// its snapshot comes once its machine is connected.
    fn follow_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.remote.clone() else {
            return;
        };
        self.reconnecting = false;
        self.remote_shown = None;
        self._io = Task::ready(());
        match crate::features::remote::follow(&at, cx) {
            Ok((session, rx)) => {
                self.backend.status = BackendStatus::Ready(Link::Remote(session));
                self._io = cx.spawn_in(window, async move |this, cx| {
                    apply_incoming(&this, &rx, cx).await;
                });
            }
            Err(error) => {
                self.backend.status = BackendStatus::Failed(error);
                self.give_back_held(cx);
            }
        }
        self.sync_chrome(cx);
        cx.notify();
    }

    /// Show the agent home's default model (`settings.json`) in the model
    /// picker while the backend starts, marked provisional, instead of "No
    /// model": read off the UI thread, it shows unless `get_state` answered
    /// first, and that answer replaces it. A tab that already shows a model
    /// (a restart) keeps it until `get_state` answers, as before. Only a home
    /// this computer reads for the tab's backend counts (`backend::
    /// agent_settings`); display only, never sent to the agent.
    fn read_provisional_model(&mut self, cx: &mut Context<Self>) {
        // That default is Gentle Shell's, not another agent's.
        if self.models.current.is_some() || self.agent.is_some() {
            self.models.provisional = Provisional::Off;
            self._provisional = Task::ready(());
            return;
        }
        self.models.provisional = Provisional::Reading;
        let runs_on = self.runs_on.clone();
        let cwd = self.cwd.clone();
        self._provisional = cx.spawn(async move |this, cx| {
            let found = cx
                .background_executor()
                .spawn(async move {
                    let runs_on =
                        runs_on.unwrap_or_else(|| crate::features::backend::for_tab(&cwd));
                    let text = crate::features::backend::agent_settings(&runs_on)?;
                    let settings = serde_json::from_str(&text).ok()?;
                    gentle_core::agent_settings::default_model(&settings)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.models.provisional.read(found);
                cx.notify();
            });
        });
    }

    /// Show the conversation `path` resumes to while the backend starts:
    /// the session file is read off the UI thread and goes through the same
    /// `load_messages` as the backend's `get_messages` answer, which then
    /// replaces it. A start begun meanwhile drops the read (the task goes);
    /// a missing, unreadable or oversized file leaves the tab as it was. A
    /// backend reached through a command reads its session files on its
    /// side (`backend::read` goes through `cat` there), so its tabs wait
    /// for it as before rather than read a path this computer may not hold.
    pub(super) fn preload_session(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.backend.preload = Preload::Reading;
        let runs_on = self.runs_on.clone();
        let cwd = self.cwd.clone();
        let file = path.clone();
        self._preload = cx.spawn(async move |this, cx| {
            let read = cx.background_executor().spawn(async move {
                let runs_on = runs_on.unwrap_or_else(|| crate::features::backend::for_tab(&cwd));
                use gentle_core::backend::Backend;
                let messages = match runs_on {
                    Backend::Local => crate::features::sessions::server_preload(&path),
                    Backend::Wsl { .. } => crate::features::sessions::resumed_messages(&path),
                    Backend::Command { .. } => None,
                };
                Some((messages?, file_session(&path)))
            });
            let Some((messages, session)) = read.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                this.genui.preload_pins(&file, cx);
                // The edits not sent in it are there from the first drawing.
                if this.backend.preload == Preload::Reading {
                    this.genui.keep_edits_for(Some(&file), &[], cx);
                }
                this.show_preloaded(messages, cx);
                if matches!(this.backend.preload, Preload::Shown(_)) {
                    // Those there are may be of the session shown before.
                    let before = this.diagrams_file.as_deref();
                    let before = before.or(this.identity.session_id());
                    if before.is_some() && before != session.as_deref() {
                        this.renew_diagrams();
                    }
                    this.diagrams_file = session;
                }
                // A pane has its surface before the tab is drawn without it.
                this.sync_view(cx);
            });
        });
    }

    /// The file's conversation, read: shown unless the backend answered
    /// `get_messages` first, or the tab already shows something (a notice)
    /// that loading it would wipe.
    pub(super) fn show_preloaded(
        &mut self,
        messages: Vec<serde_json::Value>,
        cx: &mut Context<Self>,
    ) {
        if self.backend.preload != Preload::Reading
            || !self.transcript.items.is_empty()
            || messages.is_empty()
        {
            return;
        }
        let history = self.prompt_history.clone();
        let todo = self.todo.tasks.clone();
        self.apply_messages(&messages);
        self.backend.preload = Preload::Shown(Preloaded {
            messages,
            history,
            todo,
            seeded: self.prompt_history.clone(),
        });
        self.backend.startup.file_shown();
        // A tab in the background isn't drawn, which would do it.
        self.sync_view(cx);
        cx.notify();
    }

    /// Setup is installing: start once it is done. Gentle Shell's launcher
    /// sets up a home that isn't set up yet by itself when an agent starts,
    /// running the installs `gentle-shell setup` is running into the same
    /// npm folder, and two at once fail (`ENOTEMPTY`). A running backend
    /// keeps running until then.
    fn start_after_setup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.backend.started = true;
        if !self.backend.is_ready() {
            self.backend.status = BackendStatus::Starting;
        }
        self.once_set_up(window, cx, Self::start);
        self.sync_chrome(cx);
        cx.notify();
    }

    /// Whether starting an agent of this tab waits for setup, which installs
    /// Gentle Shell: another agent doesn't.
    pub(super) fn waits_for_setup(&self, cx: &App) -> bool {
        self.remote.is_none()
            && self.agent.is_none()
            && crate::features::onboarding::setup_running(cx)
    }

    /// Do `then` once setup stops installing, instead of what waited for it.
    pub(super) fn once_set_up(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: fn(&mut Self, &mut Window, &mut Context<Self>),
    ) {
        self.backend.after_setup = true;
        self._after_setup = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(SETUP_POLL).await;
                match this.update(cx, |_, cx| crate::features::onboarding::setup_running(cx)) {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(_) => return,
                }
            }
            let _ = this.update_in(cx, then);
        });
    }

    /// Switch to `path` as soon as the backend is ready.
    pub fn resume_when_ready(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !self.awaiting_workspace_snapshot && self.link().is_some() {
            self.open_session(path, cx);
        } else {
            self.backend.pending_session = Some(path);
        }
    }

    /// Start another conversation's diagrams. Those still being drawn end in
    /// the old ones, which their jobs hold, so none reaches the new.
    pub(super) fn renew_diagrams(&mut self) {
        self.diagrams =
            std::sync::Arc::new(crate::features::files::MermaidDiagrams::of_a_conversation());
        self.diagrams_file = None;
        // What it shows drawn names images of the old ones.
        self.markdown.clear();
    }

    /// Forget the conversation shown, for another one on the same backend.
    pub(super) fn reset_conversation(&mut self) {
        self.conversation_read = false;
        self.interrupted = false;
        self.history.clear();
        self.genui.turn_to(self.conversation());
        self.transcript = Transcript::default();
        self.backend.preload = Preload::Off;
        self.renew_diagrams();
        self.expanded.clear();
        // The next one's pinned surfaces wait behind their button.
        self.genui.set_pinned_open(false);
        self.todo.apply(Vec::new());
        self.activity.jobs.clear();
        self.activity.phase = None;
        self.session_name = None;
        self.restored_title = None;
        self.activity.agents = None;
        self.activity.run_agents = Default::default();
        self.live = view::Live::default();
        self.capture = None;
        self.usage.reset_session_stats();
        self.usage.context_latch.rearm();
    }
}

impl SessionView {
    /// Run `spec` as this tab's backend, its records applied as `start`
    /// applies a resolved one's: for tests with a stand-in backend.
    #[cfg(all(test, unix))]
    pub(crate) fn start_stand_in(
        &mut self,
        spec: &pi_rpc::LaunchSpec,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (process, rx) = PiProcess::spawn(spec).expect("the stand-in backend starts");
        // Never the real one when it is first drawn.
        self.backend.started = true;
        // A process of the tab's own, as a custom command's.
        self.runs_on
            .get_or_insert(gentle_core::backend::Backend::Command { prefix: Vec::new() });
        self.backend.status = BackendStatus::Ready(Link::Local(process));
        self.run_pending_actions(cx);
        self._io = cx.spawn_in(window, async move |this, cx| {
            apply_incoming(&this, &rx, cx).await;
        });
    }

    /// Follow `served`, listed by this machine's server, as this tab's
    /// session: its stand-in process goes.
    #[cfg(all(test, unix))]
    pub(crate) fn follow_stand_in(
        &mut self,
        served: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let at = crate::features::remote::SessionRef {
            machine: gentle_core::remote_machines::THIS_MACHINE.into(),
            machine_name: "This machine".into(),
            session: served.into(),
            title: served.into(),
        };
        let (session, rx) = crate::features::remote::follow(&at, cx).unwrap();
        self.served = Some(served.into());
        self.backend.status = BackendStatus::Ready(Link::Remote(session));
        self._io = cx.spawn_in(window, async move |this, cx| {
            apply_incoming(&this, &rx, cx).await;
        });
    }

    /// Ask the stand-in backend what a real one is asked once it is up.
    #[cfg(all(test, unix))]
    pub(crate) fn ask_stand_in(&mut self, cx: &mut Context<Self>) {
        self.refresh_state(cx);
    }

    /// Write `mark` to the stand-in backend, the way answers go: whatever was
    /// sent before reaches it first. False when nothing reads it any more.
    #[cfg(all(test, unix))]
    pub(crate) fn mark(&self, mark: &str) -> bool {
        let answer = pi_rpc::UiAnswer::Value(String::new());
        self.link()
            .is_some_and(|link| link.respond_ui(mark, answer).is_ok())
    }

    /// Its model is `name`, which takes no images.
    #[cfg(all(test, unix))]
    pub(crate) fn takes_no_images(&mut self, name: &str) {
        let model =
            serde_json::json!({"provider": "p", "id": name, "name": name, "input": ["text"]});
        self.models.current = super::state::ModelInfo::parse(&model);
    }
}

/// Wait while this machine's server is still being reached (the app just
/// started; the bridge starts the server when none runs), within
/// [`THIS_MACHINE_WAIT`]: up, or what the tab says instead.
async fn this_machine_up(
    this: &WeakEntity<SessionView>,
    cx: &mut AsyncWindowContext,
) -> Result<(), String> {
    use crate::features::remote::MachineState;
    let deadline = std::time::Instant::now() + THIS_MACHINE_WAIT;
    loop {
        let state = this
            .update(cx, |_, cx| crate::features::remote::this_machine(cx))
            .ok()
            .flatten();
        let why = match state {
            Some(MachineState::Connected) => return Ok(()),
            Some(MachineState::Connecting) if std::time::Instant::now() < deadline => {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                continue;
            }
            Some(MachineState::Connecting) => ServerTrouble::NoAnswer {
                secs: THIS_MACHINE_WAIT.as_secs(),
            },
            Some(MachineState::Unreachable(why) | MachineState::Refused(why)) => {
                return Err(local_agent_error(ServerTrouble::Down(&why)));
            }
            None => ServerTrouble::Down("this machine's server isn't connected"),
        };
        return Err(local_agent_error(why));
    }
}

/// This machine, as its server says it is.
fn this_server(cx: &App) -> Option<&crate::features::remote::Machine> {
    let mut machines = crate::features::remote::get(cx)?.machines().iter();
    machines.find(|machine| machine.saved.is_this_machine())
}

/// The conversation file this machine's server lists its session `served` with.
fn listed_file(served: Option<&str>, cx: &App) -> Option<PathBuf> {
    let mut sessions = this_server(cx)?.sessions.iter();
    let session = sessions.find(|session| Some(session.id.as_str()) == served)?;
    session.session_file.as_ref().map(PathBuf::from)
}

/// What a tab says whose conversation `file` isn't there.
fn file_missing(file: &std::path::Path, cx: &App) -> String {
    let why = language::text(cx, "session.lifecycle.file_missing");
    why.replace("{path}", &file.display().to_string())
}

/// How long a tab waits for this machine's server before it says the
/// server didn't answer.
const THIS_MACHINE_WAIT: Duration = Duration::from_secs(15);

/// WSL and containers receive their variables through the inner `env` command.
/// Keep the original spec unchanged for version probes.
fn direct_agent_spec(spec: &pi_rpc::LaunchSpec) -> pi_rpc::LaunchSpec {
    let mut child = spec.clone();
    if let Some(host) = child
        .args
        .iter()
        .position(|arg| arg == "GENTLE_SHELL_INTERACTIVE_HOST=1")
    {
        child
            .args
            .insert(host + 1, "GENTLE_SHELL_GPUI_GIT_OWNER=1".into());
    }
    child
}

/// What this machine's server adds to its own launch for a local tab: the
/// tab's variables (`env`, and its canvas in `files`), the app's instance
/// record (as `features::backend::launch_spec` gives a local agent), and the
/// app's toolchain, instructions and extensions.
fn served_launch(
    env: &[(String, String)],
    files: &[(String, &std::path::Path)],
) -> pi_rpc::remote::relay::Launch {
    let text = |path: &std::path::Path| path.to_string_lossy().into_owned();
    let mut variables = env.to_vec();
    variables.extend(files.iter().map(|(key, file)| (key.clone(), text(file))));
    if let Some(record) = crate::platform::instance::record_path() {
        variables.push((crate::platform::instance::AGENT_ENV.into(), text(&record)));
    }
    let options = pi_rpc::LaunchOptions::current();
    pi_rpc::remote::relay::Launch {
        env: variables,
        system_prompt: options.system_prompt.as_deref().map(text),
        extensions: options.extensions.iter().map(|file| text(file)).collect(),
        path: options.extra_path.iter().map(|dir| text(dir)).collect(),
    }
}

/// Apply what the backend sends to the tab `this`, in order, until it stops
/// or the tab is gone. Each batch is applied at once; its repaint comes at
/// the stream's pace ([`crate::shared::ui::repaint_stream`]).
async fn apply_incoming(
    this: &WeakEntity<SessionView>,
    rx: &async_channel::Receiver<pi_rpc::Incoming>,
    cx: &mut AsyncWindowContext,
) {
    while let Ok(first) = rx.recv().await {
        // One update for what is already queued, as much as
        // `UPDATE_BUDGET` allows.
        let deadline = Instant::now() + UPDATE_BUDGET;
        if this
            .update_in(cx, |this, window, cx| {
                this.stream_batch(queued_until(first, rx, deadline), window, cx)
            })
            .is_err()
        {
            break;
        }
        if !rx.is_empty() {
            // A burst: let the loop handle input and draw before the rest
            // (`recv` would return at once without it).
            smol::future::yield_now().await;
        }
    }
}

/// How long one update goes on applying queued `Incoming` items. A burst
/// beyond it goes on in later updates, in order, after the event loop has
/// drawn; nothing is dropped.
const UPDATE_BUDGET: Duration = Duration::from_millis(4);

/// `first` plus what is queued behind it, in arrival order, until
/// `deadline`: each item is taken as the one before it was applied, so the
/// budget counts applying them. Whatever is not taken stays queued.
fn queued_until<T>(
    first: T,
    rx: &async_channel::Receiver<T>,
    deadline: Instant,
) -> impl Iterator<Item = T> + '_ {
    std::iter::once(first).chain(std::iter::from_fn(move || {
        if Instant::now() >= deadline {
            return None;
        }
        rx.try_recv().ok()
    }))
}

/// What one picker selection should do, from the permission slice's answer to
/// `set_permission_mode`.
enum ModeAction {
    /// Send the RPC request and wait for the server's truth: never write the
    /// default file or restart for this.
    Request,
    /// The peer does not offer the live switch: keep the legacy save+restart
    /// path once.
    Legacy,
    /// A failure: report, never fall back.
    Report,
}

fn mode_action(report: Option<&Report>) -> ModeAction {
    match report {
        None => ModeAction::Request,
        Some(Report::Unsupported) | Some(Report::UnsupportedMethod) => ModeAction::Legacy,
        Some(_) => ModeAction::Report,
    }
}

/// The notice a tab that switches permission mode once the turn ends shows:
/// "Permissions switch to X when the current turn ends."
fn mode_switch(cx: &App, mode: gentle_core::gentle_state::PermissionMode) -> String {
    format!(
        "{} {} {}",
        language::text(cx, "session.lifecycle.mode_switch.prefix"),
        language::text(cx, mode.label_key()),
        language::text(cx, "session.lifecycle.mode_switch.suffix")
    )
}

#[cfg(test)]
mod tests {
    use pi_rpc::desktop_rpc::{AuthStatus, DesktopErrorInfo, DesktopRpcError, ReloadCredentials};

    use std::time::{Duration, Instant};

    use super::{ModeAction, mode_action, queued_until};
    use super::{ReadFailure, ReadOutcome, Report, Settled, credentials_settled};

    #[test]
    fn git_owner_is_only_on_the_direct_rpc_child() {
        for prefix in [
            ["wsl.exe", "-d", "Ubuntu", "--exec"],
            ["docker", "exec", "-i", "workspace"],
        ] {
            let launch = prefix.map(str::to_string);
            let spec = pi_rpc::remote_backend(&launch, None, None, &[], |file| {
                Some(file.display().to_string())
            })
            .unwrap();
            let child = super::direct_agent_spec(&spec);
            let owner = "GENTLE_SHELL_GPUI_GIT_OWNER=1";
            assert!(!spec.args.iter().any(|arg| arg == owner));
            let env = child.args.iter().position(|arg| arg == "env").unwrap();
            let shell = child
                .args
                .iter()
                .position(|arg| arg == "gentle-shell")
                .unwrap();
            assert_eq!(
                &child.args[shell..shell + 3],
                ["gentle-shell", "--mode", "rpc"]
            );
            let vars = &child.args[env + 1..shell];
            assert!(
                vars.iter()
                    .any(|arg| arg == "GENTLE_SHELL_INTERACTIVE_HOST=1")
            );
            assert_eq!(vars.iter().filter(|arg| *arg == owner).count(), 1);
        }
        // gentle-ai's managed install names no `gentle-shell`.
        let managed = crate::features::backend::managed_at("/i");
        let launch = ["wsl.exe".to_string()];
        let spec = pi_rpc::remote_backend(&launch, Some(&managed), None, &[], |_| None).unwrap();
        let child = super::direct_agent_spec(&spec);
        let at = |wanted: &str| child.args.iter().position(|arg| arg == wanted).unwrap();
        assert!(at("env") < at("GENTLE_SHELL_GPUI_GIT_OWNER=1"));
        assert!(at("GENTLE_SHELL_GPUI_GIT_OWNER=1") < at("/i/runtime/node/bin/node"));
    }

    fn reloaded(reloaded: bool, aborted: bool) -> ReadOutcome {
        ReadOutcome::CredentialsReloaded(ReloadCredentials {
            reloaded,
            aborted,
            failed_providers: Vec::new(),
            status: AuthStatus {
                providers: Vec::new(),
                truncated: false,
            },
        })
    }

    /// Only a registry Gentle Shell rebuilt keeps the tab running; anything
    /// else restarts it as before, except a backend already replaced.
    #[test]
    fn only_a_reloaded_registry_spares_the_restart() {
        assert_eq!(
            credentials_settled(&reloaded(true, false)),
            Settled::Reloaded
        );
        assert_eq!(credentials_settled(&reloaded(true, true)), Settled::Restart);
        assert_eq!(
            credentials_settled(&reloaded(false, false)),
            Settled::Restart
        );
        assert_eq!(
            credentials_settled(&ReadOutcome::Failed(ReadFailure::Timeout)),
            Settled::Restart
        );
        assert_eq!(
            credentials_settled(&ReadOutcome::Failed(ReadFailure::Dropped)),
            Settled::Restarted
        );
    }

    #[test]
    fn an_update_takes_what_is_queued_in_order_while_its_budget_lasts() {
        let taken = |first, rx: &async_channel::Receiver<i32>, deadline| {
            queued_until(first, rx, deadline).collect::<Vec<_>>()
        };
        let later = Instant::now() + Duration::from_secs(60);
        let (tx, rx) = async_channel::unbounded();
        for n in 1..=4 {
            tx.try_send(n).unwrap();
        }
        assert_eq!(taken(rx.try_recv().unwrap(), &rx, later), vec![1, 2, 3, 4]);
        assert!(rx.is_empty());

        // A burst well past the old 128-item update: all of it, in order.
        for n in 0..1000 {
            tx.try_send(n).unwrap();
        }
        assert_eq!(
            taken(rx.try_recv().unwrap(), &rx, later),
            (0..1000).collect::<Vec<_>>()
        );

        // Budget spent: only the item that woke the update; the rest stays
        // queued, in order, for the next one. Nothing is dropped.
        for n in 5..=7 {
            tx.try_send(n).unwrap();
        }
        assert_eq!(taken(rx.try_recv().unwrap(), &rx, Instant::now()), vec![5]);
        assert_eq!(taken(rx.try_recv().unwrap(), &rx, later), vec![6, 7]);

        // An update that stops partway (a restart) leaves the rest queued.
        for n in 8..=11 {
            tx.try_send(n).unwrap();
        }
        let mut update = queued_until(rx.try_recv().unwrap(), &rx, later);
        assert_eq!((update.next(), update.next()), (Some(8), Some(9)));
        drop(update);
        assert_eq!(rx.len(), 2);
        assert_eq!(taken(rx.try_recv().unwrap(), &rx, later), vec![10, 11]);

        // A closed channel still yields what was queued before closing.
        tx.try_send(13).unwrap();
        tx.try_send(14).unwrap();
        drop(tx);
        assert_eq!(taken(rx.try_recv().unwrap(), &rx, later), vec![13, 14]);
    }

    #[test]
    fn a_picker_selection_requests_legacy_or_reports() {
        // No report: the RPC request goes out; never a file write or restart.
        assert!(matches!(mode_action(None), ModeAction::Request));
        // Missing capability or a server `unsupported_method` keeps the legacy
        // save+restart path once.
        assert!(matches!(
            mode_action(Some(&Report::Unsupported)),
            ModeAction::Legacy
        ));
        assert!(matches!(
            mode_action(Some(&Report::UnsupportedMethod)),
            ModeAction::Legacy
        ));
        // Every other failure is reported, never silently fallen back to.
        let failure = Report::Failure(DesktopRpcError::RequestInFlight {
            request_id: "desktop-1".into(),
        });
        assert!(matches!(mode_action(Some(&failure)), ModeAction::Report));
        let persist = Report::PersistError(DesktopErrorInfo {
            code: "readonly".into(),
            message: "nope".into(),
        });
        assert!(matches!(mode_action(Some(&persist)), ModeAction::Report));
        // Capabilities still loading, and a timeout, must report instead of
        // writing the default file or restarting through the legacy path.
        assert!(matches!(
            mode_action(Some(&Report::NotReady)),
            ModeAction::Report
        ));
        assert!(matches!(
            mode_action(Some(&Report::Timeout)),
            ModeAction::Report
        ));
    }

    /// A headless tab whose backend is `program`, reached as a command
    /// backend (its prefix), so the launch never looks for this computer's
    /// `gentle-shell`. Not started yet: marked started, so drawing it
    /// doesn't start it either.
    #[cfg(unix)]
    fn tab_on<'a>(
        program: &std::path::Path,
        cx: &'a mut gpui::TestAppContext,
    ) -> (
        gpui_kit::Entity<super::SessionView>,
        &'a mut gpui::VisualTestContext,
    ) {
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let cwd = program.parent().unwrap().to_path_buf();
        let prefix = vec![program.to_string_lossy().into_owned()];
        // In the kit's root, as in the app: a message given back says so there.
        let mut shown = None;
        let (_, cx) = cx.add_window_view(|window, cx| {
            let view = gpui_kit::AppContext::new(cx, |cx| {
                let mut view = super::SessionView::new(cwd, None, window, cx, false);
                view.runs_on = Some(gentle_core::backend::Backend::Command { prefix });
                view.backend.started = true;
                view
            });
            shown = Some(view.clone());
            gpui_kit::component::Root::new(view, window, cx)
        });
        (shown.unwrap(), cx)
    }

    /// A fresh, empty temp dir for one test: the fake launcher appends to
    /// its log, so a leftover from an earlier run with this pid goes first.
    #[cfg(unix)]
    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("gs-lifecycle-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A fake `gentle-shell` in `dir`, logging to `dir/log`. RPC mode starts
    /// at once and notes the tab's first command. `--version` answers
    /// `version` only once `dir/release` exists, and gives up after about
    /// 10 s, so a failed test leaves no probe behind. Anything else (the
    /// login PATH probe) fails.
    #[cfg(unix)]
    fn fake_launcher(dir: &std::path::Path, version: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt as _;

        let program = dir.join("gentle-shell");
        std::fs::write(
            &program,
            format!(
                "#!/bin/sh\ndir='{}'\ncase \" $* \" in\n\
                 *' --version ')\n\
                 i=0\n\
                 while [ ! -e \"$dir/release\" ]; do\n\
                 i=$((i + 1)); [ \"$i\" -gt 200 ] && exit 1\n\
                 sleep 0.05\n\
                 done\n\
                 echo version >> \"$dir/log\"; echo 'gentle-shell {version}' ;;\n\
                 *' --mode rpc ')\n\
                 echo rpc >> \"$dir/log\"; read -r line; echo talked >> \"$dir/log\"\n\
                 exec cat > /dev/null ;;\n\
                 *) exit 1 ;;\n\
                 esac\n",
                dir.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        program
    }

    /// The lines of `dir/log` so far.
    #[cfg(unix)]
    fn log(dir: &std::path::Path) -> Vec<String> {
        std::fs::read_to_string(dir.join("log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    }

    /// Whether `done` holds within 10 s: real processes and their reader
    /// threads run on their own time. Only a bound, never a pass condition.
    #[cfg(unix)]
    fn within(mut done: impl FnMut() -> bool) -> bool {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !done() {
            if std::time::Instant::now() > deadline {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        true
    }

    /// Stop the tab's backend and wait until it is gone.
    #[cfg(unix)]
    fn stop(view: &gpui_kit::Entity<super::SessionView>, cx: &mut gpui::VisualTestContext) {
        use super::BackendStatus;

        view.read_with(cx, |view, _| assert!(view.shutdown_backend()));
        let exited = within(|| {
            cx.run_until_parked();
            view.read_with(cx, |view, _| {
                matches!(view.backend.status, BackendStatus::Exited(_))
            })
        });
        assert!(exited, "the backend did not exit");
    }

    /// The backend starts, and the tab talks to it, while `--version` (a
    /// cold Node start) is still held; its answer still shows once released.
    #[cfg(unix)]
    #[gpui::test]
    fn the_tab_talks_to_its_backend_before_the_version_probe_ends(cx: &mut gpui::TestAppContext) {
        use super::BackendStatus;

        let dir = temp_dir("version");
        let program = fake_launcher(&dir, "9.9.9");

        // A real process: its reader threads wake the tab.
        cx.executor().allow_parking();
        let (view, cx) = tab_on(&program, cx);
        // The probe is released only once the tab has talked to its backend
        // (or, failing that, at the deadline, so nothing hangs).
        let release = std::thread::spawn({
            let dir = dir.clone();
            move || {
                let talked = within(|| log(&dir).iter().any(|line| line == "talked"));
                let held = !log(&dir).iter().any(|line| line == "version");
                std::fs::write(dir.join("release"), "").unwrap();
                (talked, held)
            }
        });
        view.update_in(cx, |view, window, cx| view.start(window, cx));
        // Runs the probe too, which waits for the release.
        cx.run_until_parked();

        let (talked, held) = release.join().unwrap();
        assert!(
            talked,
            "the tab never talked to its backend while --version was held"
        );
        assert!(held);
        view.read_with(cx, |view, _| {
            assert!(matches!(view.backend.status, BackendStatus::Ready(_)));
            assert_eq!(view.backend.version.as_deref(), Some("9.9.9"));
            // The diagnostics see the spawn; the fake backend never wrote
            // or answered.
            let startup = view.resources().startup.expect("no startup steps");
            let (resolved, spawned) = (startup.resolved_ms.unwrap(), startup.spawned_ms.unwrap());
            assert!(resolved <= spawned);
            assert_eq!(
                (
                    startup.first_record_ms,
                    startup.state_ms,
                    startup.messages_ms
                ),
                (None, None, None)
            );
        });
        assert_eq!(log(&dir), ["rpc", "talked", "version"]);

        stop(&view, cx);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A tab restarted onto another backend while the first one's version
    /// is on its way never shows that version: the answer belongs to the
    /// task the restart replaced.
    #[cfg(unix)]
    #[gpui::test]
    fn a_restart_drops_the_old_backends_version(cx: &mut gpui::TestAppContext) {
        use super::BackendStatus;

        let first_dir = temp_dir("restart-a");
        let second_dir = temp_dir("restart-b");
        let first = fake_launcher(&first_dir, "1.1.1");
        let second = fake_launcher(&second_dir, "2.2.2");

        cx.executor().allow_parking();
        let (view, cx) = tab_on(&first, cx);
        view.update_in(cx, |view, window, cx| view.start(window, cx));
        // The test scheduler runs a probe on this thread, in one step: step
        // until the first backend's `--version` has answered, before the tab
        // applies it.
        std::fs::write(first_dir.join("release"), "").unwrap();
        let answered = within(|| {
            cx.executor().tick();
            log(&first_dir).iter().any(|line| line == "version")
        });
        assert!(answered, "the first backend's --version never answered");
        let first_pid = view.read_with(cx, |view, _| {
            assert_eq!(view.backend.version, None);
            let BackendStatus::Ready(super::Link::Local(process)) = &view.backend.status else {
                panic!("the first backend is not running");
            };
            process.pid()
        });

        // `/reload`'s restart, onto the second launcher.
        view.update_in(cx, |view, window, cx| {
            view.runs_on = Some(gentle_core::backend::Backend::Command {
                prefix: vec![second.to_string_lossy().into_owned()],
            });
            view.restart_backend(window, cx);
        });
        std::fs::write(second_dir.join("release"), "").unwrap();
        let mut shown = Vec::new();
        let settled = within(|| {
            cx.executor().tick();
            let version = view.read_with(cx, |view, _| view.backend.version.clone());
            if !shown.contains(&version) {
                shown.push(version.clone());
            }
            version.as_deref() == Some("2.2.2")
        });
        assert!(settled, "the second backend's version never showed");
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert_eq!(view.backend.version.as_deref(), Some("2.2.2"));
        });
        assert_eq!(shown, [None, Some("2.2.2".to_string())]);

        // The first backend is gone too, not just replaced.
        let gone = within(|| {
            !std::process::Command::new("kill")
                .args(["-0", &first_pid.to_string()])
                .stderr(std::process::Stdio::null())
                .status()
                .unwrap()
                .success()
        });
        assert!(gone, "the first backend is still running");
        stop(&view, cx);
        std::fs::remove_dir_all(&first_dir).unwrap();
        std::fs::remove_dir_all(&second_dir).unwrap();
    }

    /// An outside update's restart offer acts only on a tab still running
    /// the version it was offered for, and a restarted tab runs no known
    /// version until its new backend answers, so a second click restarts
    /// nothing.
    #[cfg(unix)]
    #[gpui::test]
    fn an_update_offer_restarts_only_tabs_still_on_its_version(cx: &mut gpui::TestAppContext) {
        use super::BackendStatus;

        let dir = temp_dir("outside-update");
        let program = fake_launcher(&dir, "1.1.1");
        std::fs::write(dir.join("release"), "").unwrap();
        cx.executor().allow_parking();
        let (view, cx) = tab_on(&program, cx);
        view.update_in(cx, |view, window, cx| view.start(window, cx));
        let pid = |view: &super::SessionView| match &view.backend.status {
            BackendStatus::Ready(super::Link::Local(process)) => Some(process.pid()),
            _ => None,
        };
        let known = within(|| {
            cx.run_until_parked();
            view.read_with(cx, |view, _| view.running_shell().is_some())
        });
        assert!(known, "the tab never learned its version");
        let first = view.read_with(cx, |view, _| pid(view)).unwrap();

        view.update_in(cx, |view, window, cx| {
            view.restart_if_runs("0.0.9", window, cx)
        });
        view.read_with(cx, |view, _| assert_eq!(pid(view), Some(first)));

        view.update_in(cx, |view, window, cx| {
            view.restart_if_runs("1.1.1", window, cx);
            assert_eq!(view.running_shell(), None);
            view.restart_if_runs("1.1.1", window, cx);
        });
        let restarted = within(|| {
            cx.run_until_parked();
            view.read_with(cx, |view, _| {
                pid(view).is_some_and(|pid| pid != first) && view.running_shell().is_some()
            })
        });
        assert!(restarted, "the tab did not restart onto a new backend");
        let starts = || log(&dir).iter().filter(|line| *line == "rpc").count();
        assert!(within(|| starts() >= 2), "the new backend never started");
        cx.run_until_parked();
        assert_eq!(starts(), 2, "one offer restarted the tab more than once");
        stop(&view, cx);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// While a resume is launching, the tab exposes the conversation it is
    /// launching separately from `session_file` (which is still empty after
    /// `pending_session` is taken); the launch identity clears once the launch
    /// succeeds and `session_file` takes over.
    #[cfg(unix)]
    #[gpui::test]
    fn a_resuming_tab_keeps_its_launching_session_until_the_launch_ends(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = temp_dir("launch-session");
        let program = args_launcher(&dir);
        let conversation = dir.join("conversation.jsonl");

        cx.executor().allow_parking();
        let (view, cx) = tab_on(&program, cx);
        view.update_in(cx, |view, window, cx| {
            view.backend.pending_session = Some(conversation.clone());
            view.start(window, cx);
            assert_eq!(view.session_file(), None);
            assert_eq!(view.launching_session(), Some(&conversation));
        });
        let started = within(|| {
            cx.run_until_parked();
            view.read_with(cx, |view, _| view.backend.is_ready())
        });
        assert!(started, "the resuming tab never started");
        view.read_with(cx, |view, _| {
            assert_eq!(view.session_file(), Some(conversation.clone()));
            assert_eq!(view.launching_session(), None);
        });
        stop(&view, cx);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A resume launch abandoned without finishing (its task dropped, the
    /// backend not running) no longer reports the conversation as launching,
    /// so the open-tab checks don't count a tab that never launched it. A
    /// `shutdown_backend` during the launch does not abandon it: it only stops
    /// a running backend, and the launch still ends on its own.
    #[cfg(unix)]
    #[gpui::test]
    fn an_abandoned_resume_launch_stops_reporting_its_session(cx: &mut gpui::TestAppContext) {
        use super::BackendStatus;

        let dir = temp_dir("launch-abandoned");
        let program = args_launcher(&dir);
        let conversation = dir.join("conversation.jsonl");

        cx.executor().allow_parking();
        let (view, cx) = tab_on(&program, cx);
        view.update_in(cx, |view, window, cx| {
            view.backend.pending_session = Some(conversation.clone());
            view.start(window, cx);
            assert_eq!(view.launching_session(), Some(&conversation));
            assert!(!view.shutdown_backend(), "nothing runs yet to shut down");
            assert_eq!(view.launching_session(), Some(&conversation));
            // The launch task goes and the tab is left with no backend.
            view._io = gpui_kit::Task::ready(());
            view.backend.status = BackendStatus::Exited(None);
            assert_eq!(view.launching_session(), None);
        });
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A failed startup clears the launch identity too, so a session that
    /// failed to launch does not stay blocked as open in its tab.
    #[cfg(unix)]
    #[gpui::test]
    fn a_failed_resume_launch_clears_its_launching_session(cx: &mut gpui::TestAppContext) {
        use super::BackendStatus;

        let dir = temp_dir("launch-fail");
        let program = dir.join("missing-gentle-shell");
        let conversation = dir.join("conversation.jsonl");

        cx.executor().allow_parking();
        let (view, cx) = tab_on(&program, cx);
        view.update_in(cx, |view, window, cx| {
            view.backend.pending_session = Some(conversation.clone());
            view.start(window, cx);
            assert_eq!(view.launching_session(), Some(&conversation));
        });
        let failed = within(|| {
            cx.run_until_parked();
            view.read_with(cx, |view, _| {
                matches!(view.backend.status, BackendStatus::Failed(_))
            })
        });
        assert!(failed, "the tab with a missing launcher did not fail");
        view.read_with(cx, |view, _| {
            assert_eq!(view.launching_session(), None);
            assert_eq!(view.session_file(), None);
        });
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A backend that can't start still fails the tab with the same message.
    #[cfg(unix)]
    #[gpui::test]
    fn a_backend_that_cannot_start_fails_the_tab(cx: &mut gpui::TestAppContext) {
        use super::BackendStatus;

        let dir = temp_dir("missing");
        let program = dir.join("gentle-shell");
        let (view, cx) = tab_on(&program, cx);
        view.update_in(cx, |view, window, cx| view.start(window, cx));
        cx.run_until_parked();

        view.read_with(cx, |view, _| {
            let BackendStatus::Failed(error) = &view.backend.status else {
                panic!("the tab did not fail");
            };
            assert_eq!(
                *error,
                format!(
                    "failed to start {}: No such file or directory (os error 2)",
                    program.display()
                )
            );
            assert_eq!(view.backend.version, None);
        });
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// While setup installs, a tab starts no backend: Gentle Shell's
    /// launcher would set its home up by itself, the same installs into the
    /// same npm folder at once. Retried after an install meanwhile, the tab
    /// waits, and starts once, by itself, when setup is done.
    #[cfg(unix)]
    #[gpui::test]
    fn a_tab_waits_for_setup_to_start_its_backend(cx: &mut gpui::TestAppContext) {
        use super::BackendStatus;

        let dir = temp_dir("setup");
        let program = fake_launcher(&dir, "9.9.9");
        std::fs::write(dir.join("release"), "").unwrap();
        cx.executor().allow_parking();
        let (view, cx) = tab_on(&program, cx);
        // gentle-shell was missing when the tab first started.
        view.update(cx, |view, _| {
            view.backend.status = BackendStatus::Failed("not installed".into());
        });
        let setup = cx.update(|_, cx| crate::features::onboarding::hold_setup(cx));

        // Retried after the Gentle Shell step, then asked to start again.
        view.update_in(cx, |view, window, cx| {
            view.retry_start(window, cx);
            view.start(window, cx);
        });
        cx.executor().advance_clock(super::SETUP_POLL * 3);
        cx.run_until_parked();
        assert_eq!(log(&dir), Vec::<String>::new(), "started during setup");
        view.read_with(cx, |view, _| {
            assert!(matches!(view.backend.status, BackendStatus::Starting));
            assert!(view.backend.after_setup);
        });

        drop(setup);
        cx.executor().advance_clock(super::SETUP_POLL);
        let started = within(|| {
            cx.run_until_parked();
            view.read_with(cx, |view, _| view.backend.is_ready())
        });
        assert!(started, "the tab never started once setup was done");
        // Ready means spawned; the launcher notes its start on its own time.
        let starts = || log(&dir).iter().filter(|line| *line == "rpc").count();
        assert!(within(|| starts() >= 1), "the backend never started");
        let pid = |view: &super::SessionView| match &view.backend.status {
            BackendStatus::Ready(super::Link::Local(process)) => Some(process.pid()),
            _ => None,
        };
        let first = view
            .read_with(cx, |view, _| pid(view))
            .expect("no backend process");
        cx.executor().advance_clock(super::SETUP_POLL * 3);
        cx.run_until_parked();
        // A second start would replace the process, logged or not yet.
        view.read_with(cx, |view, _| assert_eq!(pid(view), Some(first)));
        assert_eq!(starts(), 1, "one backend, started once");

        stop(&view, cx);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A tab whose folder is gone starts nothing (no launcher blamed) and
    /// keeps the conversation it would resume; moved to a folder that
    /// exists, it starts there on a new conversation.
    #[cfg(unix)]
    #[gpui::test]
    fn a_tab_whose_folder_is_gone_starts_nothing_and_keeps_its_conversation(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::BackendStatus;

        let dir = temp_dir("gone");
        let program = fake_launcher(&dir, "1.0.0");
        std::fs::write(dir.join("release"), "").unwrap();
        let gone = dir.join("shop.worktrees").join("restore-me");
        let conversation = std::path::PathBuf::from("conversation.jsonl");

        cx.executor().allow_parking();
        let (view, cx) = tab_on(&program, cx);
        view.update_in(cx, |view, window, cx| {
            view.cwd = gone.clone();
            view.backend.pending_session = Some(conversation.clone());
            view.start(window, cx);
        });
        cx.run_until_parked();
        view.read_with(cx, |view, _| {
            assert!(matches!(view.backend.status, BackendStatus::FolderMissing));
            assert_eq!(view.cwd(), &gone);
            assert_eq!(view.session_file(), Some(conversation.clone()));
        });
        assert!(
            log(&dir).is_empty(),
            "a backend started in a folder that's gone"
        );

        view.update_in(cx, |view, window, cx| {
            view.change_cwd(dir.clone(), window, cx)
        });
        let talked = within(|| {
            cx.run_until_parked();
            log(&dir).iter().any(|line| line == "talked")
        });
        assert!(talked, "the tab did not start in the folder it moved to");
        view.read_with(cx, |view, _| {
            assert!(matches!(view.backend.status, BackendStatus::Ready(_)));
            assert_eq!(view.session_file(), None);
        });
        stop(&view, cx);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A fake `gentle-shell` in `dir` that logs each RPC launch with its
    /// arguments, then stays up until its input closes.
    #[cfg(unix)]
    fn args_launcher(dir: &std::path::Path) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt as _;

        let program = dir.join("gentle-shell");
        std::fs::write(
            &program,
            format!(
                "#!/bin/sh\ncase \" $* \" in\n\
                 *' --mode rpc '*) echo \"rpc $*\" >> '{}/log'; exec cat > /dev/null ;;\n\
                 *) exit 1 ;;\n\
                 esac\n",
                dir.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        program
    }

    /// A tab whose backend stopped after a conversation (a crash, the
    /// process killed) starts again from its "stopped" card, on the same
    /// conversation: the composer is disabled while it's stopped, so this
    /// is the only way back short of closing the tab.
    #[cfg(unix)]
    #[gpui::test]
    fn a_tab_whose_backend_stopped_restarts_on_its_conversation(cx: &mut gpui::TestAppContext) {
        use gentle_core::transcript::NoticeLevel;

        let dir = temp_dir("stopped");
        let program = args_launcher(&dir);
        let conversation = dir.join("conversation.jsonl");

        cx.executor().allow_parking();
        let (view, cx) = tab_on(&program, cx);
        view.update_in(cx, |view, window, cx| view.start(window, cx));
        let started = within(|| {
            cx.run_until_parked();
            view.read_with(cx, |view, _| view.backend.is_ready())
        });
        assert!(started, "the tab never started");
        stop(&view, cx);

        view.update_in(cx, |view, window, cx| {
            view.session_file = Some(conversation.clone());
            view.transcript
                .notice(NoticeLevel::Info, "an earlier turn".into());
            view.restart_stopped(window, cx);
        });
        let resumed = within(|| {
            cx.run_until_parked();
            log(&dir)
                .iter()
                .any(|line| line.contains(&format!("--session {}", conversation.display())))
        });
        assert!(
            resumed,
            "the stopped tab did not restart on its conversation"
        );
        view.read_with(cx, |view, _| assert!(view.backend.is_ready()));
        stop(&view, cx);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The same card's Try again, on a backend that could not start: once
    /// what was missing is back, the tab starts.
    #[cfg(unix)]
    #[gpui::test]
    fn a_tab_whose_backend_could_not_start_tries_again(cx: &mut gpui::TestAppContext) {
        use super::BackendStatus;

        let dir = temp_dir("failed");
        let program = args_launcher(&dir);

        cx.executor().allow_parking();
        let (view, cx) = tab_on(&program, cx);
        view.update_in(cx, |view, window, cx| {
            view.backend.status = BackendStatus::Failed("not installed".into());
            view.restart_stopped(window, cx);
        });
        let started = within(|| {
            cx.run_until_parked();
            log(&dir).iter().any(|line| line.starts_with("rpc "))
        });
        assert!(started, "Try again did not start the backend");
        view.read_with(cx, |view, _| assert!(view.backend.is_ready()));
        stop(&view, cx);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A local tab's agent runs only in this machine's server: with the
    /// server down, the tab fails saying why and starts no agent in the
    /// app. Its Try again asks the server again.
    #[cfg(unix)]
    #[gpui::test]
    fn a_local_tab_without_this_machine_s_server_fails_and_starts_no_agent(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::BackendStatus;
        use crate::features::remote::{MachineState, set_this_machine};
        use gentle_core::remote_machines::{ServerTrouble, local_agent_error, server_missing};

        let dir = temp_dir("unserved");
        cx.executor().allow_parking();
        let (view, cx) = tab_on(&dir.join("gentle-shell"), cx);
        let missing = format!("{}.", server_missing(true));
        cx.update(|_, cx| {
            crate::features::remote::load(None, None, false, cx);
            set_this_machine(MachineState::Refused(missing.clone()), cx);
        });
        let failed_with = |expected: String, cx: &mut gpui::VisualTestContext| {
            let failed = within(|| {
                cx.run_until_parked();
                view.read_with(cx, |view, _| {
                    matches!(&view.backend.status, BackendStatus::Failed(error) if *error == expected)
                })
            });
            let status = view.read_with(cx, |view, _| match &view.backend.status {
                BackendStatus::Failed(error) => format!("failed: {error}"),
                BackendStatus::Ready(_) => "an agent started".into(),
                _ => "not failed".into(),
            });
            assert!(failed, "the tab did not fail with {expected:?}: {status}");
            view.read_with(cx, |view, _| assert!(view.process().is_none()));
        };

        view.update_in(cx, |view, window, cx| {
            view.runs_on = Some(gentle_core::backend::Backend::Local);
            view.start(window, cx);
        });
        failed_with(local_agent_error(ServerTrouble::Down(&missing)), cx);

        let down = "could not start /opt/gentle-shell-server: Permission denied (os error 13).";
        cx.update(|_, cx| set_this_machine(MachineState::Unreachable(down.into()), cx));
        view.update_in(cx, |view, window, cx| view.restart_stopped(window, cx));
        failed_with(local_agent_error(ServerTrouble::Down(down)), cx);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Restart on a stopped local tab follows its session again while this
    /// machine's server still runs it (a fresh snapshot); restarting its
    /// agent would end its jobs and helpers. A session whose agent failed
    /// restarts, and one the server no longer lists isn't replaced by another.
    #[cfg(unix)]
    #[gpui::test]
    fn restart_follows_again_a_session_this_machine_s_server_still_runs(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::BackendStatus;
        use pi_rpc::remote::relay::{Activity, SessionInfo};
        use std::io::BufRead as _;

        // The tab resolves a launcher before it asks the server.
        if crate::features::workspace::isolated_with_shell(
            "features::session::lifecycle::tests::restart_follows_again_a_session_this_machine_s_server_still_runs",
            false,
        ) {
            return;
        }
        let dir = temp_dir("served");
        cx.executor().allow_parking();
        let (view, cx) = tab_on(&dir.join("gentle-shell"), cx);
        cx.update(|_, cx| crate::features::remote::load(None, None, false, cx));
        let sessions = vec![
            SessionInfo::named("running", "running"),
            SessionInfo {
                activity: Some(Activity::Error),
                error: Some("the agent exited with code 1".into()),
                ..SessionInfo::named("failed", "failed")
            },
        ];
        // What the server gets when the stopped tab of `served` restarts.
        let mut restart = |served: &str| {
            let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
            let connection = pi_rpc::remote::Connection::plain(
                pi_rpc::remote::Stream::Unix(ours),
                "this machine".into(),
            )
            .unwrap();
            let (sent, received) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                for line in std::io::BufReader::new(theirs).lines() {
                    let Ok(line) = line else { break };
                    let Ok(message) = serde_json::from_str::<serde_json::Value>(&line) else {
                        continue;
                    };
                    // The tab's own requests to the agent don't count.
                    let kind = message["type"].as_str().unwrap_or_default();
                    if ["attach", "restart", "open"].contains(&kind) {
                        let session = message["session"].as_str().unwrap_or_default();
                        let _ = sent.send(format!("{kind} {session}").trim_end().to_string());
                    }
                }
            });
            cx.update(|_, cx| {
                crate::features::remote::serve_this_machine(connection, sessions.clone(), cx)
            });
            view.update_in(cx, |view, window, cx| {
                view.runs_on = Some(gentle_core::backend::Backend::Local);
                view.served = Some(served.into());
                view.backend.status = BackendStatus::Exited(None);
                view.restart_stopped(window, cx);
            });
            let mut asked = Vec::new();
            within(|| {
                cx.run_until_parked();
                asked.extend(received.try_iter());
                asked
                    .iter()
                    .any(|sent: &String| sent.starts_with("attach") || sent == "open")
                    || view.read_with(cx, |view, _| {
                        matches!(view.backend.status, super::BackendStatus::Failed(_))
                    })
            });
            asked
        };

        assert_eq!(restart("running"), ["attach running"]);
        assert_eq!(restart("failed"), ["restart failed", "attach failed"]);
        assert!(restart("gone").is_empty(), "another one was opened");
        fails_with(&view, "can't be found", cx);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A reopened tab (⇧⌘T) follows again the session its server keeps
    /// running hidden after the tab closed, which no list shows; once the
    /// server stopped it, a tab that knows nothing else of it says so.
    #[cfg(unix)]
    #[gpui::test]
    fn a_reopened_tab_follows_again_the_closed_session_its_server_keeps(
        cx: &mut gpui::TestAppContext,
    ) {
        use pi_rpc::remote::relay::SessionInfo;
        use std::io::BufRead as _;

        // The tab resolves a launcher before it asks the server.
        if crate::features::workspace::isolated_with_shell(
            "features::session::lifecycle::tests::a_reopened_tab_follows_again_the_closed_session_its_server_keeps",
            false,
        ) {
            return;
        }
        let dir = temp_dir("reopened");
        cx.executor().allow_parking();
        let (view, cx) = tab_on(&dir.join("gentle-shell"), cx);
        cx.update(|_, cx| crate::features::remote::load(None, None, false, cx));
        // What the server gets when the reopened tab of `served` starts.
        let mut reopen = |served: &str, sessions: Vec<SessionInfo>| {
            let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
            let connection = pi_rpc::remote::Connection::plain(
                pi_rpc::remote::Stream::Unix(ours),
                "this machine".into(),
            )
            .unwrap();
            let (sent, received) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                for line in std::io::BufReader::new(theirs).lines() {
                    let Ok(line) = line else { break };
                    let Ok(message) = serde_json::from_str::<serde_json::Value>(&line) else {
                        continue;
                    };
                    let kind = message["type"].as_str().unwrap_or_default();
                    if ["attach", "restart", "open"].contains(&kind) {
                        let session = message["session"].as_str().unwrap_or_default();
                        let _ = sent.send(format!("{kind} {session}").trim_end().to_string());
                    }
                }
            });
            cx.update(|_, cx| {
                crate::features::remote::serve_this_machine(connection, sessions, cx)
            });
            // Hidden from every list a person sees.
            let shown = cx.update(|_, cx| {
                crate::features::remote::get(cx).unwrap().machines()[0]
                    .sessions
                    .len()
            });
            assert_eq!(shown, 0);
            view.update_in(cx, |view, window, cx| {
                view.runs_on = Some(gentle_core::backend::Backend::Local);
                view.follow_served(Some(served.into()));
                view.start(window, cx);
            });
            let mut asked = Vec::new();
            within(|| {
                cx.run_until_parked();
                asked.extend(received.try_iter());
                asked
                    .iter()
                    .any(|sent: &String| sent.starts_with("attach") || sent == "open")
                    || view.read_with(cx, |view, _| {
                        matches!(view.backend.status, super::BackendStatus::Failed(_))
                    })
            });
            asked
        };

        let closed = SessionInfo {
            closed: true,
            ..SessionInfo::named("closed", "closed")
        };
        assert_eq!(reopen("closed", vec![closed]), ["attach closed"]);
        assert!(reopen("closed", Vec::new()).is_empty(), "another opened");
        fails_with(&view, "can't be found", cx);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Its server may answer an open with the session another tab was just
    /// given: refused, the second tab neither claims it nor ends it when it
    /// closes.
    #[cfg(unix)]
    #[gpui::test]
    fn a_tab_refused_a_session_open_in_another_leaves_it_alone(cx: &mut gpui::TestAppContext) {
        use super::BackendStatus;
        use crate::features::remote::{
            MachineState, SessionRef, follow, reconnect, serve_this_machine, set_machine_state,
        };
        use gentle_core::remote_machines::THIS_MACHINE;
        use std::io::{BufRead as _, Write as _};

        if crate::features::workspace::isolated_with_shell(
            "features::session::lifecycle::tests::a_tab_refused_a_session_open_in_another_leaves_it_alone",
            false,
        ) {
            return;
        }
        let dir = temp_dir("refused");
        cx.executor().allow_parking();
        let (view, cx) = tab_on(&dir.join("gentle-shell"), cx);
        cx.update(|_, cx| crate::features::remote::load(None, None, false, cx));
        // A server that answers every open with the session `one`.
        let (sent, received) = std::sync::mpsc::channel();
        let connect = || {
            let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
            let sent = sent.clone();
            std::thread::spawn(move || {
                let mut answers = theirs.try_clone().unwrap();
                for line in std::io::BufReader::new(theirs).lines() {
                    let Ok(line) = line else { break };
                    let message: serde_json::Value = serde_json::from_str(&line).unwrap();
                    let answer = match message["type"].as_str() {
                        Some("list") => serde_json::json!({"type": "sessions", "sessions": []}),
                        Some("open") => serde_json::json!({"type": "opened", "id": message["id"],
                            "session": "one"}),
                        _ => serde_json::json!({"type": "ignored"}),
                    };
                    writeln!(answers, "{answer}").unwrap();
                    let _ = sent.send(message);
                }
            });
            pi_rpc::remote::Connection::plain(
                pi_rpc::remote::Stream::Unix(ours),
                "this machine".into(),
            )
            .unwrap()
        };
        let hello = serde_json::json!({"closeUndo": true});
        cx.update(|_, cx| {
            serve_this_machine(connect(), Vec::new(), cx);
            reconnect(THIS_MACHINE, Some(connect()), &hello, cx);
            set_machine_state(THIS_MACHINE, MachineState::Connected, cx);
        });
        let one = SessionRef {
            machine: THIS_MACHINE.into(),
            machine_name: "This machine".into(),
            session: "one".into(),
            title: "one".into(),
        };
        let first = cx.update(|_, cx| follow(&one, cx)).unwrap();

        let mut claimed = Vec::new();
        // Also one that remembers it: saved twice, by an older app.
        for remembered in [None, Some("one".to_string())] {
            view.update_in(cx, |view, window, cx| {
                view.runs_on = Some(gentle_core::backend::Backend::Local);
                view.follow_served(remembered);
                view.backend.pending_session = Some(dir.join("one.jsonl"));
                view.start(window, cx);
            });
            let refused = within(|| {
                // It may find the server still connecting, and look again.
                cx.executor()
                    .advance_clock(std::time::Duration::from_millis(100));
                cx.run_until_parked();
                view.read_with(
                    cx,
                    |view, _| matches!(&view.backend.status, BackendStatus::Failed(why) if why.contains("already open")),
                )
            });
            assert!(refused, "the second tab was not refused");
            view.update(cx, |view, cx| view.close_agent(cx));
            claimed.push(view.read_with(cx, |view, _| view.served().map(str::to_string)));
        }
        // Past anything the close sent.
        cx.update(|_, cx| crate::features::remote::close_session(THIS_MACHINE, "last", None, cx))
            .unwrap();
        loop {
            let message = received
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();
            if message["type"] == "close" {
                assert_eq!(message["session"], "last", "the first tab's was closed");
                break;
            }
        }
        assert_eq!(claimed, [None, None]);
        drop(first);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A tab opened on a session of this machine's server shows the
    /// conversation file the server listed for it at once, before its
    /// (sleeping) agent answers the attach.
    #[cfg(unix)]
    #[gpui::test]
    fn a_served_tab_shows_its_listed_file_while_its_agent_wakes(cx: &mut gpui::TestAppContext) {
        use std::io::BufRead as _;

        if crate::features::workspace::isolated_with_shell(
            "features::session::lifecycle::tests::a_served_tab_shows_its_listed_file_while_its_agent_wakes",
            false,
        ) {
            return;
        }
        let dir = temp_dir("served-file");
        let file = dir.join("asleep.jsonl");
        let lines = [
            serde_json::json!({"type": "session", "version": 3, "id": "asleep", "cwd": "/w",
                   "timestamp": "2026-01-01T00:00:00.000Z"}),
            serde_json::json!({"type": "message", "id": "a", "parentId": null,
                   "message": {"role": "user", "content": "from the file"}}),
        ];
        let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
        std::fs::write(&file, text).unwrap();
        cx.executor().allow_parking();
        let (view, cx) = tab_on(&dir.join("gentle-shell"), cx);
        cx.update(|_, cx| crate::features::remote::load(None, None, false, cx));
        // A server that takes the attach and never answers it.
        let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        let connection = pi_rpc::remote::Connection::plain(
            pi_rpc::remote::Stream::Unix(ours),
            "this machine".into(),
        )
        .unwrap();
        std::thread::spawn(move || for _ in std::io::BufReader::new(theirs).lines() {});
        cx.update(|_, cx| crate::features::remote::serve_this_machine(connection, Vec::new(), cx));
        view.update_in(cx, |view, window, cx| {
            view.runs_on = Some(gentle_core::backend::Backend::Local);
            view.follow_served(Some("asleep".into()));
            view.served_file = Some(file.clone());
            view.start(window, cx);
        });
        let shown = within(|| {
            cx.run_until_parked();
            view.read_with(cx, |view, _| !view.transcript.items.is_empty())
        });
        assert!(shown, "the listed file was not shown");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A WSL distro or a command backend still runs its agent from the
    /// app, whatever this machine's server does.
    #[cfg(unix)]
    #[gpui::test]
    fn a_command_backend_runs_its_agent_from_the_app_with_the_server_down(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::features::remote::{MachineState, set_this_machine};

        let dir = temp_dir("command-unserved");
        let program = args_launcher(&dir);
        cx.executor().allow_parking();
        let (view, cx) = tab_on(&program, cx);
        cx.update(|_, cx| {
            crate::features::remote::load(None, None, false, cx);
            set_this_machine(MachineState::Unreachable("down.".into()), cx);
        });
        view.update_in(cx, |view, window, cx| view.start(window, cx));
        let started = within(|| {
            cx.run_until_parked();
            log(&dir).iter().any(|line| line.starts_with("rpc "))
        });
        assert!(started, "the command backend did not start");
        view.read_with(cx, |view, _| assert!(view.process().is_some()));
        stop(&view, cx);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A stand-in backend that answers every command with success.
    #[cfg(unix)]
    fn echo_backend(dir: &std::path::Path) -> pi_rpc::LaunchSpec {
        let script = r#"while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
  printf '{"type":"response","id":"%s","command":"x","success":true,"data":{}}\n' "$id"
done"#;
        pi_rpc::LaunchSpec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            cwd: dir.to_path_buf(),
            env: Vec::new(),
            launcher: "/bin/sh".into(),
            bundled: None,
        }
    }

    /// A local tab's request is answered through its backend, and an answer
    /// that comes after another backend replaced that one is dropped: it
    /// belongs to a conversation the tab no longer shows.
    #[cfg(unix)]
    #[gpui::test]
    fn an_answer_applies_only_while_its_backend_is_the_tabs(cx: &mut gpui::TestAppContext) {
        use std::cell::RefCell;
        use std::rc::Rc;

        let dir = temp_dir("answers");
        let spec = echo_backend(&dir);
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            cx.set_reduce_motion(true);
        });
        let (view, cx) = cx.add_window_view(|window, cx| {
            let mut view = super::SessionView::new(dir.clone(), None, window, cx, false);
            view.start_stand_in(&spec, window, cx);
            view
        });
        let applied: Rc<RefCell<Vec<&str>>> = Rc::default();
        let ask = |name: &'static str, view: &mut super::SessionView, cx: &mut gpui::Context<_>| {
            let applied = applied.clone();
            view.request(
                serde_json::json!({"type": "echo"}),
                cx,
                move |_, result, _| {
                    assert!(result.is_ok(), "{result:?}");
                    applied.borrow_mut().push(name);
                },
            );
        };
        let settle = |cx: &mut gpui::VisualTestContext, done: &dyn Fn() -> bool| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !done() {
                assert!(std::time::Instant::now() < deadline, "never answered");
                cx.run_until_parked();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };

        view.update(cx, |view, cx| ask("first", view, cx));
        settle(cx, &|| applied.borrow().len() == 1);

        // The first backend stays alive, so its answer does come.
        let first = view.read_with(cx, |view, _| view.process()).unwrap();
        view.update_in(cx, |view, window, cx| {
            ask("replaced", view, cx);
            view.start_stand_in(&spec, window, cx);
        });
        // Its pipe keeps order: once this is answered, so was the request.
        smol::block_on(first.request(serde_json::json!({"type": "marker"}))).unwrap();
        cx.run_until_parked();
        view.update(cx, |view, cx| ask("second", view, cx));
        settle(cx, &|| applied.borrow().len() == 2);
        assert_eq!(*applied.borrow(), ["first", "second"]);

        first.shutdown(std::time::Duration::ZERO);
        stop(&view, cx);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A resume that could not start is tried again on its conversation, never
    /// on an empty one.
    #[cfg(unix)]
    #[gpui::test]
    fn try_again_keeps_the_conversation_a_failed_start_was_to_resume(
        cx: &mut gpui::TestAppContext,
    ) {
        use super::BackendStatus;
        use crate::features::remote::{MachineState, serve_this_machine, set_this_machine};
        use std::io::BufRead as _;

        if crate::features::workspace::isolated_with_shell(
            "features::session::lifecycle::tests::try_again_keeps_the_conversation_a_failed_start_was_to_resume",
            false,
        ) {
            return;
        }
        let dir = temp_dir("again");
        let file = dir.join("one.jsonl");
        std::fs::write(&file, "").unwrap();
        cx.executor().allow_parking();
        let (view, cx) = tab_on(&dir.join("gentle-shell"), cx);
        cx.update(|_, cx| {
            crate::features::remote::load(None, None, false, cx);
            set_this_machine(MachineState::Refused("down.".into()), cx);
        });
        let failed = |cx: &mut gpui::VisualTestContext| {
            within(|| {
                cx.run_until_parked();
                view.read_with(cx, |view, _| {
                    matches!(view.backend.status, BackendStatus::Failed(_))
                })
            })
        };
        view.update_in(cx, |view, window, cx| {
            view.runs_on = Some(gentle_core::backend::Backend::Local);
            view.backend.pending_session = Some(file.clone());
            view.start(window, cx);
        });
        assert!(failed(cx));
        // Once while it is still down, too.
        view.update_in(cx, |view, window, cx| view.restart_stopped(window, cx));
        assert!(failed(cx));

        let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        let connection = pi_rpc::remote::Connection::plain(
            pi_rpc::remote::Stream::Unix(ours),
            "this machine".into(),
        )
        .unwrap();
        let (sent, received) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(theirs).lines() {
                let Ok(line) = line else { break };
                let message: serde_json::Value = serde_json::from_str(&line).unwrap_or_default();
                if message["type"] == "open" {
                    let _ = sent.send(message["resume"].clone());
                }
            }
        });
        cx.update(|_, cx| serve_this_machine(connection, Vec::new(), cx));
        view.update_in(cx, |view, window, cx| view.restart_stopped(window, cx));
        let mut resumed = None;
        within(|| {
            cx.run_until_parked();
            resumed = received.try_recv().ok();
            resumed.is_some()
        });
        assert_eq!(resumed, Some(serde_json::json!(file)), "what it opens");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// This machine's server from here on, listing `sessions`: what it is
    /// asked for a tab, as `kind session file`.
    #[cfg(unix)]
    fn serve(
        sessions: Vec<pi_rpc::remote::relay::SessionInfo>,
        cx: &mut gpui::VisualTestContext,
    ) -> std::sync::mpsc::Receiver<String> {
        use std::io::BufRead as _;

        let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        let connection = pi_rpc::remote::Connection::plain(
            pi_rpc::remote::Stream::Unix(ours),
            "this machine".into(),
        )
        .unwrap();
        let (sent, received) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(theirs).lines() {
                let Ok(line) = line else { break };
                let message: serde_json::Value = serde_json::from_str(&line).unwrap_or_default();
                let text = |key: &str| message[key].as_str().unwrap_or_default().to_string();
                if ["attach", "restart", "open"].contains(&text("type").as_str()) {
                    let asked = [text("type"), text("session"), text("resume")];
                    let _ = sent.send(asked.join(" ").trim_end().to_string());
                }
            }
        });
        cx.update(|_, cx| crate::features::remote::serve_this_machine(connection, sessions, cx));
        received
    }

    /// This machine's server from here on, its session `running` on the
    /// conversation `file` and, when `busy`, in the middle of a turn: it
    /// answers each attach with that. What it is asked, as [`serve`], or
    /// `bash` for a command, and where it says more.
    #[cfg(unix)]
    fn serve_running(
        file: &std::path::Path,
        busy: bool,
        cx: &mut gpui::VisualTestContext,
    ) -> (
        std::sync::mpsc::Receiver<String>,
        std::os::unix::net::UnixStream,
    ) {
        use crate::features::remote::{get, reconnect};
        use gentle_core::remote_machines::THIS_MACHINE;
        use pi_rpc::remote::relay::{self, SessionInfo};
        use std::io::{BufRead as _, Write as _};

        let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        let connection = pi_rpc::remote::Connection::plain(
            pi_rpc::remote::Stream::Unix(ours),
            "this machine".into(),
        )
        .unwrap();
        let (sent, received) = std::sync::mpsc::channel();
        let (says, mut answers) = (theirs.try_clone().unwrap(), theirs.try_clone().unwrap());
        let file = file.display().to_string();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(theirs).lines() {
                let Ok(line) = line else { break };
                let message: serde_json::Value = serde_json::from_str(&line).unwrap_or_default();
                let text = |key: &str| message[key].as_str().unwrap_or_default().to_string();
                let state = serde_json::json!({"sessionId": "running", "sessionFile": file,
                    "isStreaming": busy});
                let answer = match text("type").as_str() {
                    "list" => relay::sessions(&[SessionInfo {
                        session_file: Some(file.clone()),
                        ..SessionInfo::named("running", "running")
                    }]),
                    "attach" => {
                        relay::snapshot("running", serde_json::json!([]), state, Vec::new())
                    }
                    _ => serde_json::json!({"type": "ignored"}),
                };
                if ["attach", "restart", "open"].contains(&text("type").as_str()) {
                    let asked = [text("type"), text("session"), text("resume")];
                    let _ = sent.send(asked.join(" ").trim_end().to_string());
                }
                if message["command"]["type"] == "bash" {
                    let _ = sent.send("bash".into());
                }
                let _ = writeln!(answers, "{answer}");
            }
        });
        cx.update(|_, cx| {
            reconnect(THIS_MACHINE, Some(connection), &serde_json::json!({}), cx);
        });
        let listed = within(|| {
            cx.run_until_parked();
            cx.update(|_, cx| get(cx).unwrap().machines()[0].sessions_known())
        });
        assert!(listed, "its sessions never came");
        (received, says)
    }

    /// The first thing `server` is asked from now on.
    #[cfg(unix)]
    fn first_asked(
        server: &std::sync::mpsc::Receiver<String>,
        cx: &mut gpui::VisualTestContext,
    ) -> String {
        let mut asked = None;
        within(|| {
            cx.run_until_parked();
            asked = server.try_recv().ok();
            asked.is_some()
        });
        asked.expect("the server was asked nothing")
    }

    /// Wait for the tab to say it could not start, with `why` in it.
    #[cfg(unix)]
    fn fails_with(
        view: &gpui_kit::Entity<super::SessionView>,
        why: &str,
        cx: &mut gpui::VisualTestContext,
    ) {
        let failed = within(|| {
            cx.run_until_parked();
            view.read_with(cx, |view, _| {
                matches!(&view.backend.status, super::BackendStatus::Failed(said) if said.contains(why))
            })
        });
        assert!(failed, "the tab did not fail with {why:?}");
    }

    /// A tab of this machine whose server is down, not started yet, or
    /// `None` in the process that only runs the test `name` in one of its own.
    #[cfg(unix)]
    fn tab_with_the_server_down<'a>(
        name: &str,
        dir: &std::path::Path,
        cx: &'a mut gpui::TestAppContext,
    ) -> Option<(
        gpui_kit::Entity<super::SessionView>,
        &'a mut gpui::VisualTestContext,
    )> {
        use crate::features::remote::{MachineState, load, set_this_machine};

        let name = format!("features::session::lifecycle::tests::{name}");
        if crate::features::workspace::isolated_with_shell(&name, false) {
            return None;
        }
        std::fs::write(dir.join("one.jsonl"), "").unwrap();
        cx.executor().allow_parking();
        let (view, cx) = tab_on(&dir.join("gentle-shell"), cx);
        cx.update(|_, cx| {
            load(None, None, false, cx);
            set_this_machine(MachineState::Refused("down.".into()), cx);
        });
        view.update(cx, |view, _| {
            view.runs_on = Some(gentle_core::backend::Backend::Local);
        });
        Some((view, cx))
    }

    /// A tab whose start failed is tried again on its conversation, also when
    /// it fails more than once or something else starts it (the settings
    /// changed), never on an empty one.
    #[cfg(unix)]
    #[gpui::test]
    fn a_failed_start_is_retried_on_its_conversation(cx: &mut gpui::TestAppContext) {
        let dir = temp_dir("retry");
        let Some((view, cx)) =
            tab_with_the_server_down("a_failed_start_is_retried_on_its_conversation", &dir, cx)
        else {
            return;
        };
        let file = dir.join("one.jsonl");
        view.update_in(cx, |view, window, cx| {
            view.follow_served(Some("gone".into()));
            view.backend.pending_session = Some(file.clone());
            view.start(window, cx);
        });
        for again in [
            super::SessionView::retry_start,
            super::SessionView::reload_models,
        ] {
            fails_with(&view, "down.", cx);
            view.update_in(cx, again);
        }
        fails_with(&view, "down.", cx);

        let server = serve(Vec::new(), cx);
        view.update_in(cx, |view, window, cx| view.retry_start(window, cx));
        let opens = format!("open  {}", file.display());
        assert_eq!(first_asked(&server, cx), opens);
        // Its server hasn't answered yet.
        view.update_in(cx, |view, window, cx| view.reload_models(window, cx));
        assert_eq!(first_asked(&server, cx), opens);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A retry follows the session its server still runs, instead of
    /// restarting it, when no setting nor folder changed meanwhile.
    #[cfg(unix)]
    #[gpui::test]
    fn a_retry_follows_the_session_its_server_still_runs(cx: &mut gpui::TestAppContext) {
        use pi_rpc::remote::relay::SessionInfo;

        let dir = temp_dir("retry-served");
        let Some((view, cx)) = tab_with_the_server_down(
            "a_retry_follows_the_session_its_server_still_runs",
            &dir,
            cx,
        ) else {
            return;
        };
        let closed = SessionInfo {
            closed: true,
            ..SessionInfo::named("running", "running")
        };
        // Reopened in time, the one its closed tab left counts too.
        for (attach, listed) in [
            (true, SessionInfo::named("running", "running")),
            (false, SessionInfo::named("running", "running")),
            (true, closed),
        ] {
            for again in [
                super::SessionView::retry_start,
                super::SessionView::restart_stopped,
            ] {
                cx.update(|_, cx| {
                    use crate::features::remote::{MachineState, set_this_machine};
                    set_this_machine(MachineState::Refused("down.".into()), cx)
                });
                view.update_in(cx, |view, window, cx| {
                    view.follow_served(Some("running".into()));
                    view.attach_served = attach;
                    view.backend.pending_session = Some(dir.join("one.jsonl"));
                    view.start(window, cx);
                });
                fails_with(&view, "down.", cx);
                let server = serve(vec![listed.clone()], cx);
                view.update_in(cx, again);
                assert_eq!(first_asked(&server, cx), "attach running");
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A session whose agent ended refuses to be followed: a retry starts it
    /// again on its conversation, also when the list that says so comes after
    /// the press. A first start still follows it, and so shows why it ended.
    #[cfg(unix)]
    #[gpui::test]
    fn a_retry_starts_again_the_session_whose_agent_ended(cx: &mut gpui::TestAppContext) {
        use crate::features::remote::{MachineState, set_this_machine};
        use pi_rpc::remote::relay::{Activity, SessionInfo};

        let dir = temp_dir("retry-ended");
        let name = "a_retry_starts_again_the_session_whose_agent_ended";
        let Some((view, cx)) = tab_with_the_server_down(name, &dir, cx) else {
            return;
        };
        let file = dir.join("one.jsonl");
        let ended = SessionInfo {
            activity: Some(Activity::Error),
            session_file: Some(file.display().to_string()),
            ..SessionInfo::named("ended", "ended")
        };
        // Saved only with its session, or with its file.
        for saved in [None, Some(file.clone())] {
            for (listed_first, changed) in [(true, false), (false, false), (false, true)] {
                for again in [
                    super::SessionView::retry_start,
                    super::SessionView::restart_stopped,
                ] {
                    let case = format!("{saved:?}, listed first: {listed_first}, {changed}");
                    let start = |cx: &mut gpui::VisualTestContext| {
                        view.update_in(cx, |view, window, cx| {
                            view.session_file = None;
                            view.follow_served(Some("ended".into()));
                            view.backend.pending_session = saved.clone();
                            view.start(window, cx);
                        });
                    };
                    let server = serve(vec![ended.clone()], cx);
                    start(cx);
                    assert_eq!(first_asked(&server, cx), "attach ended", "{case}");

                    cx.update(|_, cx| set_this_machine(MachineState::Refused("down.".into()), cx));
                    start(cx);
                    fails_with(&view, "down.", cx);
                    if changed {
                        view.update_in(cx, |view, window, cx| view.reload_models(window, cx));
                        fails_with(&view, "down.", cx);
                    }
                    let server = if listed_first {
                        let server = serve(vec![ended.clone()], cx);
                        view.update_in(cx, again);
                        server
                    } else {
                        cx.update(|_, cx| set_this_machine(MachineState::Connecting, cx));
                        view.update_in(cx, again);
                        cx.run_until_parked();
                        let server = serve(vec![ended.clone()], cx);
                        // It looks for its server again after a moment.
                        cx.executor()
                            .advance_clock(std::time::Duration::from_millis(100));
                        server
                    };
                    let restarts = format!("restart ended {}", file.display());
                    assert_eq!(first_asked(&server, cx), restarts, "{case}");
                    // The new agent already has the changed setting.
                    view.read_with(cx, |view, _| {
                        assert!(!view.backend.restart_pending, "{case}")
                    });
                }
            }
        }
        // Moved to another folder, it leaves the listed conversation behind.
        cx.update(|_, cx| set_this_machine(MachineState::Refused("down.".into()), cx));
        view.update_in(cx, |view, window, cx| {
            view.follow_served(Some("ended".into()));
            view.change_cwd(dir.clone(), window, cx);
        });
        fails_with(&view, "down.", cx);
        let server = serve(vec![ended], cx);
        view.update_in(cx, |view, window, cx| view.retry_start(window, cx));
        assert_eq!(first_asked(&server, cx), "restart ended");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Refused the session another tab follows, a tab keeps its conversation:
    /// tried again it is refused again, follows it once the other tab goes,
    /// and opens its file once the server has no such session. A changed setting
    /// or an update doesn't restart the other tab's agent either.
    #[cfg(unix)]
    #[gpui::test]
    fn a_refused_tab_is_retried_on_its_conversation(cx: &mut gpui::TestAppContext) {
        use crate::features::remote::{SessionRef, follow};
        use pi_rpc::remote::relay::SessionInfo;

        let dir = temp_dir("retry-refused");
        let Some((view, cx)) =
            tab_with_the_server_down("a_refused_tab_is_retried_on_its_conversation", &dir, cx)
        else {
            return;
        };
        let file = dir.join("one.jsonl");
        let one = SessionRef {
            machine: gentle_core::remote_machines::THIS_MACHINE.into(),
            machine_name: "This machine".into(),
            session: "one".into(),
            title: "one".into(),
        };
        // Saved with its file, or only with its session.
        for saved in [Some(file.clone()), None] {
            for again in [
                super::SessionView::retry_start,
                super::SessionView::restart_stopped,
            ] {
                for unlisted in [false, true] {
                    let server = serve(
                        vec![SessionInfo {
                            session_file: Some(file.display().to_string()),
                            ..SessionInfo::named("one", "one")
                        }],
                        cx,
                    );
                    let other = cx.update(|_, cx| follow(&one, cx)).unwrap();
                    assert_eq!(first_asked(&server, cx), "attach one");
                    view.update_in(cx, |view, window, cx| {
                        view.session_file = None;
                        view.follow_served(Some("one".into()));
                        view.backend.pending_session = saved.clone();
                        view.start(window, cx);
                    });
                    for _ in 0..2 {
                        fails_with(&view, "already open", cx);
                        view.read_with(cx, |view, _| {
                            // Not its own to end, and saved with its file.
                            assert_eq!(view.conversation_here(), (Some(file.clone()), None));
                        });
                        view.update_in(cx, again);
                    }
                    for change in [
                        super::SessionView::reload_models,
                        super::SessionView::restart_for_update,
                    ] {
                        fails_with(&view, "already open", cx);
                        view.update_in(cx, change);
                    }
                    fails_with(&view, "already open", cx);
                    assert!(server.try_recv().is_err(), "the other tab's was touched");
                    drop(other);
                    let (server, expected) = match unlisted {
                        false => (server, "attach one".to_string()),
                        true => (serve(Vec::new(), cx), format!("open  {}", file.display())),
                    };
                    view.update_in(cx, again);
                    assert_eq!(first_asked(&server, cx), expected);
                }
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A tab that never had a conversation, or was moved to another folder,
    /// starts a new one, and so does its retry.
    #[cfg(unix)]
    #[gpui::test]
    fn a_retry_without_a_conversation_starts_a_new_one(cx: &mut gpui::TestAppContext) {
        use super::BackendStatus;
        use pi_rpc::remote::relay::SessionInfo;

        let dir = temp_dir("retry-new");
        let Some((view, cx)) =
            tab_with_the_server_down("a_retry_without_a_conversation_starts_a_new_one", &dir, cx)
        else {
            return;
        };
        view.update_in(cx, |view, window, cx| view.start(window, cx));
        fails_with(&view, "down.", cx);
        let server = serve(Vec::new(), cx);
        view.update_in(cx, |view, window, cx| view.retry_start(window, cx));
        assert_eq!(first_asked(&server, cx), "open");
        // Its agent named a file and stopped before anything was said.
        view.update_in(cx, |view, window, cx| {
            view.session_file = Some(dir.join("unwritten.jsonl"));
            view.backend.status = BackendStatus::Exited(None);
            view.retry_start(window, cx);
        });
        assert_eq!(first_asked(&server, cx), "open");

        cx.update(|_, cx| {
            use crate::features::remote::{MachineState, set_this_machine};
            set_this_machine(MachineState::Refused("down.".into()), cx)
        });
        view.update_in(cx, |view, window, cx| {
            view.session_file = Some(dir.join("one.jsonl"));
            view.follow_served(Some("one".into()));
            view.change_cwd(dir.clone(), window, cx);
        });
        fails_with(&view, "down.", cx);
        view.read_with(cx, |view, _| assert_eq!(view.conversation_here().0, None));
        let server = serve(Vec::new(), cx);
        view.update_in(cx, |view, window, cx| view.retry_start(window, cx));
        assert_eq!(first_asked(&server, cx), "open");
        // The folder's change restarts its session there, as before.
        let server = serve(vec![SessionInfo::named("one", "one")], cx);
        view.update_in(cx, |view, window, cx| {
            view.follow_served(Some("one".into()));
            view.change_cwd(dir.clone(), window, cx);
        });
        assert_eq!(first_asked(&server, cx), "restart one");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A tab opened on a session its server listed keeps that session's file
    /// when it can't start, and another folder doesn't take it along.
    #[cfg(unix)]
    #[gpui::test]
    fn a_tab_opened_from_the_server_keeps_the_listed_file(cx: &mut gpui::TestAppContext) {
        let dir = temp_dir("listed-kept");
        let name = "a_tab_opened_from_the_server_keeps_the_listed_file";
        let Some((view, cx)) = tab_with_the_server_down(name, &dir, cx) else {
            return;
        };
        let file = dir.join("one.jsonl");
        view.update(cx, |view, _| {
            view.follow_served(Some("one".into()));
            view.served_file = Some(file.clone());
        });
        let saved = |view: &super::SessionView| view.conversation_here().0;
        view.read_with(cx, |view, _| assert_eq!(saved(view), Some(file.clone())));
        view.update_in(cx, |view, window, cx| view.start(window, cx));
        fails_with(&view, "down.", cx);
        view.read_with(cx, |view, _| assert_eq!(saved(view), Some(file.clone())));
        // The session is gone from the server: its file is opened again.
        let server = serve(Vec::new(), cx);
        view.update_in(cx, |view, window, cx| view.retry_start(window, cx));
        assert_eq!(
            first_asked(&server, cx),
            format!("open  {}", file.display())
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `/new` answered and its file not told yet, whatever starts the tab
    /// again never opens the conversation it left. `/clone` does: it has the
    /// same messages, and the clone's file isn't known.
    #[cfg(unix)]
    #[gpui::test]
    fn a_new_conversation_never_comes_back_to_the_old_one(cx: &mut gpui::TestAppContext) {
        let dir = temp_dir("new-window");
        let name = "a_new_conversation_never_comes_back_to_the_old_one";
        let Some((view, cx)) = tab_with_the_server_down(name, &dir, cx) else {
            return;
        };
        // An agent that answers all but `get_state`.
        let script = r#"while IFS= read -r line; do
  case "$line" in *'"type":"get_state"'*) continue ;; esac
  id=$(printf '%s' "$line" | /usr/bin/sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
  printf '{"type":"response","id":"%s","success":true,"data":{}}\n' "$id"
done"#;
        let spec = pi_rpc::LaunchSpec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            cwd: dir.clone(),
            env: Vec::new(),
            launcher: "/bin/sh".into(),
            bundled: None,
        };
        let one = dir.join("one.jsonl");
        type Again = fn(
            &mut super::SessionView,
            &mut gpui_kit::Window,
            &mut gpui_kit::Context<super::SessionView>,
        );
        let back = format!("open  {}", one.display());
        for (command, again, asks) in [
            (
                "new_session",
                super::SessionView::reload_models as Again,
                "open",
            ),
            (
                "new_session",
                super::SessionView::restart_for_update,
                "open",
            ),
            ("clone", super::SessionView::restart_for_update, &back),
        ] {
            view.update_in(cx, |view, window, cx| {
                view.session_file = Some(one.clone());
                view.backend.wanted_session = view.session_file.clone();
                let said = serde_json::json!({"role": "user", "content": "hello"});
                view.transcript.load_messages(&[said]);
                view.start_stand_in(&spec, window, cx);
                view.replace_session(serde_json::json!({"type": command}), cx);
            });
            // A slow run gives time for a notice of the app in the new one.
            let old = |item: &gentle_core::transcript::Item| {
                matches!(item, gentle_core::transcript::Item::User { .. })
            };
            let switched = within(|| {
                cx.run_until_parked();
                view.read_with(cx, |view, _| !view.transcript.items.iter().any(old))
            });
            assert!(switched, "{command} was not answered");
            let server = serve(Vec::new(), cx);
            view.update_in(cx, again);
            assert_eq!(first_asked(&server, cx), asks, "{command}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A setting changed, or Gentle Shell updated, before a tab reached the
    /// session its server runs, also with that server down: the tab follows
    /// it and then its agent starts again, on the conversation it is on by
    /// then and never on one it left.
    #[cfg(unix)]
    #[gpui::test]
    fn a_change_before_a_tab_follows_its_session_restarts_it(cx: &mut gpui::TestAppContext) {
        use crate::features::remote::{MachineState, set_this_machine};

        let dir = temp_dir("change-served");
        let name = "a_change_before_a_tab_follows_its_session_restarts_it";
        let Some((view, cx)) = tab_with_the_server_down(name, &dir, cx) else {
            return;
        };
        let now = dir.join("two.jsonl");
        for change in [
            super::SessionView::reload_models,
            super::SessionView::restart_for_update,
        ] {
            // Saved with a file, or only with its session.
            for saved in [Some(dir.join("one.jsonl")), None] {
                for down in [true, false] {
                    cx.update(|_, cx| set_this_machine(MachineState::Refused("down.".into()), cx));
                    view.update_in(cx, |view, window, cx| {
                        view.session_file = None;
                        // The title of the one saved, not of where it is now.
                        view.set_restored_title(saved.as_ref().map(|_| "One".into()), cx);
                        view.follow_served(Some("running".into()));
                        view.backend.pending_session = saved.clone();
                        view.backend.pending_prompt = Some("!true".into());
                        view.start(window, cx);
                    });
                    fails_with(&view, "down.", cx);
                    if down {
                        view.update_in(cx, change);
                        fails_with(&view, "down.", cx);
                    }
                    let (server, _says) = serve_running(&now, false, cx);
                    let again = if down {
                        super::SessionView::retry_start
                    } else {
                        change
                    };
                    view.update_in(cx, again);
                    assert_eq!(first_asked(&server, cx), "attach running");
                    let restarts = format!("restart running {}", now.display());
                    assert_eq!(first_asked(&server, cx), restarts);
                    // Once: the agent it follows then is the new one, and what
                    // was to be sent goes to it.
                    assert_eq!(first_asked(&server, cx), "attach running");
                    assert_eq!(first_asked(&server, cx), "bash");
                    cx.run_until_parked();
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    cx.run_until_parked();
                    assert!(server.try_recv().is_err(), "it started again twice");
                }
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The turn its server is running when a tab with a changed setting
    /// follows it ends first.
    #[cfg(unix)]
    #[gpui::test]
    fn a_change_before_a_tab_follows_its_session_waits_for_its_turn(cx: &mut gpui::TestAppContext) {
        use std::io::Write as _;

        let dir = temp_dir("change-turn");
        let name = "a_change_before_a_tab_follows_its_session_waits_for_its_turn";
        let Some((view, cx)) = tab_with_the_server_down(name, &dir, cx) else {
            return;
        };
        let file = dir.join("one.jsonl");
        view.update_in(cx, |view, window, cx| {
            view.follow_served(Some("running".into()));
            view.backend.pending_session = Some(file.clone());
            view.start(window, cx);
        });
        fails_with(&view, "down.", cx);
        // Followed, and which conversation it is on not told yet.
        let running = pi_rpc::remote::relay::SessionInfo::named("running", "running");
        let silent = serve(vec![running], cx);
        view.update_in(cx, |view, window, cx| view.retry_start(window, cx));
        assert_eq!(first_asked(&silent, cx), "attach running");
        cx.run_until_parked();
        view.update_in(cx, |view, window, cx| view.reload_models(window, cx));
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(silent.try_recv().is_err(), "started again on a guess");

        let (server, mut says) = serve_running(&file, true, cx);
        assert_eq!(first_asked(&server, cx), "attach running");
        let follows = within(|| {
            cx.run_until_parked();
            view.read_with(cx, |view, _| view.is_running())
        });
        assert!(follows, "the turn is not shown");
        assert!(server.try_recv().is_err(), "the turn was cut");
        let settled = serde_json::json!({"type": "agent_settled"});
        writeln!(says, "{}", pi_rpc::remote::relay::event("running", settled)).unwrap();
        let restarts = format!("restart running {}", file.display());
        assert_eq!(first_asked(&server, cx), restarts);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A changed setting or folder whose restart failed is still owed: tried
    /// again, the server restarts its agent instead of the tab only following
    /// it.
    #[cfg(unix)]
    #[gpui::test]
    fn a_restart_that_failed_is_a_restart_when_tried_again(cx: &mut gpui::TestAppContext) {
        use crate::features::remote::{MachineState, set_this_machine};
        use pi_rpc::remote::relay::SessionInfo;

        let dir = temp_dir("restart-owed");
        let name = "a_restart_that_failed_is_a_restart_when_tried_again";
        let Some((view, cx)) = tab_with_the_server_down(name, &dir, cx) else {
            return;
        };
        let file = dir.join("one.jsonl");
        // A tab that had followed it knows its conversation: at once.
        for moves in [false, true] {
            for again in [
                super::SessionView::retry_start,
                super::SessionView::restart_stopped,
            ] {
                cx.update(|_, cx| set_this_machine(MachineState::Refused("down.".into()), cx));
                view.update_in(cx, |view, window, cx| {
                    view.follow_served(Some("running".into()));
                    view.backend.pending_session = Some(file.clone());
                    view.start(window, cx);
                    match moves {
                        true => view.change_cwd(dir.clone(), window, cx),
                        false => {
                            view.attach_served = false;
                            view.reload_models(window, cx);
                        }
                    }
                });
                fails_with(&view, "down.", cx);
                let server = serve(vec![SessionInfo::named("running", "running")], cx);
                view.update_in(cx, again);
                let restarts = match moves {
                    true => "restart running".to_string(),
                    false => format!("restart running {}", file.display()),
                };
                assert_eq!(first_asked(&server, cx), restarts);
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A tab that remembers only a session its server no longer lists says
    /// that its conversation can't be found, and follows it once it is
    /// listed. Another folder starts a new one there, as before.
    #[cfg(unix)]
    #[gpui::test]
    fn a_tab_whose_session_is_gone_says_so(cx: &mut gpui::TestAppContext) {
        use pi_rpc::remote::relay::SessionInfo;

        let dir = temp_dir("session-gone");
        let name = "a_tab_whose_session_is_gone_says_so";
        let Some((view, cx)) = tab_with_the_server_down(name, &dir, cx) else {
            return;
        };
        let server = serve(Vec::new(), cx);
        view.update_in(cx, |view, window, cx| {
            view.follow_served(Some("one".into()));
            view.start(window, cx);
        });
        for again in [
            super::SessionView::retry_start,
            super::SessionView::restart_stopped,
            super::SessionView::reload_models,
        ] {
            fails_with(&view, "can't be found", cx);
            view.read_with(cx, |view, _| assert_eq!(view.served(), Some("one")));
            view.update_in(cx, again);
        }
        fails_with(&view, "can't be found", cx);
        assert!(server.try_recv().is_err(), "another one was opened");

        let server = serve(vec![SessionInfo::named("one", "one")], cx);
        view.update_in(cx, |view, window, cx| view.restart_stopped(window, cx));
        assert_eq!(first_asked(&server, cx), "attach one");

        let server = serve(Vec::new(), cx);
        view.update_in(cx, |view, window, cx| {
            view.follow_served(Some("one".into()));
            view.start(window, cx);
        });
        fails_with(&view, "can't be found", cx);
        view.update_in(cx, |view, window, cx| {
            view.change_cwd(dir.clone(), window, cx)
        });
        assert_eq!(first_asked(&server, cx), "open");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A restored tab whose conversation file isn't there says so, naming it,
    /// and opens it once it is back; an agent that still runs it is followed,
    /// as before.
    #[cfg(unix)]
    #[gpui::test]
    fn a_tab_whose_file_is_not_there_says_so_and_opens_it_once_back(cx: &mut gpui::TestAppContext) {
        use pi_rpc::remote::relay::SessionInfo;

        let dir = temp_dir("file-gone");
        let name = "a_tab_whose_file_is_not_there_says_so_and_opens_it_once_back";
        let Some((view, cx)) = tab_with_the_server_down(name, &dir, cx) else {
            return;
        };
        let file = dir.join("disk/sessions/one.jsonl");
        let said = file.display().to_string();
        let start = |cx: &mut gpui::VisualTestContext| {
            view.update_in(cx, |view, window, cx| {
                view.session_file = None;
                view.set_restored_title(Some("Saved conversation".into()), cx);
                view.follow_served(Some("one".into()));
                view.backend.pending_session = Some(file.clone());
                view.start(window, cx);
            });
        };
        let asleep = SessionInfo {
            session_file: Some(said.clone()),
            hibernated: true,
            ..SessionInfo::named("one", "one")
        };
        // Its server gone, or with an agent that would wake without the file,
        // or that started afresh without it.
        for listed in [
            Vec::new(),
            vec![asleep.clone()],
            vec![SessionInfo::named("one", "one")],
        ] {
            for again in [
                super::SessionView::retry_start,
                super::SessionView::restart_stopped,
            ] {
                let server = serve(listed.clone(), cx);
                start(cx);
                fails_with(&view, &said, cx);
                view.update_in(cx, again);
                fails_with(&view, &said, cx);
                view.read_with(cx, |view, _| {
                    assert_eq!(view.conversation_here().0, Some(file.clone()));
                });
                assert!(server.try_recv().is_err(), "another one was opened");
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(&file, "").unwrap();
                view.update_in(cx, again);
                assert_eq!(first_asked(&server, cx), format!("open  {said}"));
                std::fs::remove_dir_all(dir.join("disk")).unwrap();
            }
        }
        let awake = SessionInfo {
            hibernated: false,
            ..asleep
        };
        let server = serve(vec![awake], cx);
        start(cx);
        assert_eq!(first_asked(&server, cx), "attach one");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A conversation that never had a message has a path and no file: it
    /// opens empty, in a tab without a title and in a canvas, while the folder
    /// of every conversation is there. A canvas's is said when it isn't.
    #[cfg(unix)]
    #[gpui::test]
    fn a_conversation_never_written_opens_empty(cx: &mut gpui::TestAppContext) {
        let dir = temp_dir("never-written");
        let name = "a_conversation_never_written_opens_empty";
        let Some((view, cx)) = tab_with_the_server_down(name, &dir, cx) else {
            return;
        };
        let file = dir.join("never.jsonl");
        for canvas in [false, true] {
            let server = serve(Vec::new(), cx);
            view.update_in(cx, |view, window, cx| {
                if canvas {
                    view.set_canvas(dir.join("canvas.json"));
                }
                view.follow_served((!canvas).then(|| "one".into()));
                match canvas {
                    true => view.backend.pending_session = Some(file.clone()),
                    false => view.keep_unwritten(Some(file.clone())),
                }
                view.start(window, cx);
            });
            let opens = format!("open  {}", file.display());
            assert_eq!(first_asked(&server, cx), opens, "canvas: {canvas}");
        }
        let file = dir.join("disk/sessions/one.jsonl");
        view.update_in(cx, |view, window, cx| {
            view.backend.pending_session = Some(file.clone());
            view.start(window, cx);
        });
        fails_with(&view, &file.display().to_string(), cx);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A tab moved to another folder before it started leaves there the
    /// session and the file it was to show.
    #[cfg(unix)]
    #[gpui::test]
    fn a_tab_moved_before_it_starts_leaves_its_conversation(cx: &mut gpui::TestAppContext) {
        use pi_rpc::remote::relay::SessionInfo;

        let dir = temp_dir("moved-early");
        let name = "a_tab_moved_before_it_starts_leaves_its_conversation";
        let Some((view, cx)) = tab_with_the_server_down(name, &dir, cx) else {
            return;
        };
        let elsewhere = dir.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        for (listed, asks) in [
            (Vec::new(), "open"),
            (vec![SessionInfo::named("one", "one")], "restart one"),
        ] {
            let server = serve(listed, cx);
            view.update_in(cx, |view, window, cx| {
                view.backend.started = false;
                view.follow_served(Some("one".into()));
                view.served_file = Some(dir.join("one.jsonl"));
                view.change_cwd(elsewhere.clone(), window, cx);
                assert_eq!(view.conversation_here().0, None);
                view.start(window, cx);
            });
            assert_eq!(first_asked(&server, cx), asks);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A tab that follows another machine's session has no file to resume here:
    /// a changed setting or folder leaves it as it was.
    #[cfg(unix)]
    #[gpui::test]
    fn a_remote_tab_started_again_resumes_no_file(cx: &mut gpui::TestAppContext) {
        let dir = temp_dir("again-remote");
        let (view, cx) = tab_on(&dir.join("gentle-shell"), cx);
        cx.update(|_, cx| crate::features::remote::load(None, None, false, cx));
        let there = Some(std::path::PathBuf::from("/there/one.jsonl"));
        view.update_in(cx, |view, window, cx| {
            view.remote = Some(crate::features::remote::SessionRef {
                machine: "studio".into(),
                machine_name: "Studio".into(),
                session: "one".into(),
                title: "one".into(),
            });
            view.session_file = there.clone();
            view.restart_backend(window, cx);
            assert_eq!(view.backend.pending_session, None);
            view.change_cwd(dir.clone(), window, cx);
            assert_eq!(view.backend.pending_session, None);
            assert_eq!(view.session_file(), there);
        });
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Refused the session another tab follows, which then goes on with
    /// another conversation: tried again, the tab opens its own file.
    #[cfg(unix)]
    #[gpui::test]
    fn a_refused_tab_opens_its_file_once_the_session_moved_on(cx: &mut gpui::TestAppContext) {
        use crate::features::remote::{MachineState, SessionRef, follow, set_this_machine};
        use pi_rpc::remote::relay::SessionInfo;

        let dir = temp_dir("refused-moved");
        let name = "a_refused_tab_opens_its_file_once_the_session_moved_on";
        let Some((view, cx)) = tab_with_the_server_down(name, &dir, cx) else {
            return;
        };
        let file = dir.join("one.jsonl");
        let on = |file: &std::path::Path| SessionInfo {
            session_file: Some(file.display().to_string()),
            ..SessionInfo::named("one", "one")
        };
        let one = SessionRef {
            machine: gentle_core::remote_machines::THIS_MACHINE.into(),
            machine_name: "This machine".into(),
            session: "one".into(),
            title: "one".into(),
        };
        let _server = serve(vec![on(&file)], cx);
        let other = cx.update(|_, cx| follow(&one, cx)).unwrap();
        view.update_in(cx, |view, window, cx| {
            view.follow_served(Some("one".into()));
            view.backend.pending_session = Some(file.clone());
            view.start(window, cx);
        });
        fails_with(&view, "already open", cx);
        drop(other);
        // Asked while its machine connects again: the list that comes tells.
        cx.update(|_, cx| set_this_machine(MachineState::Connecting, cx));
        view.update_in(cx, |view, window, cx| view.restart_stopped(window, cx));
        cx.run_until_parked();
        let server = serve(vec![on(&dir.join("other.jsonl"))], cx);
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(100));
        assert_eq!(
            first_asked(&server, cx),
            format!("open  {}", file.display())
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A tab whose saved server session is of before its workspace ran on
    /// another backend: a changed setting restarts its agent once.
    #[cfg(unix)]
    #[gpui::test]
    fn a_command_backend_restarts_its_agent_once_for_a_change(cx: &mut gpui::TestAppContext) {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = temp_dir("command-change");
        let program = dir.join("gentle-shell");
        let script = format!(
            r#"#!/bin/sh
case " $* " in
*' --mode rpc '*) echo rpc >> '{}/log'
printf '{{"type":"session_info_changed","name":"x"}}\n'
exec cat > /dev/null ;;
*) exit 1 ;;
esac
"#,
            dir.display()
        );
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        cx.executor().allow_parking();
        let (view, cx) = tab_on(&program, cx);
        let file = dir.join("one.jsonl");
        std::fs::write(&file, "").unwrap();
        view.update_in(cx, |view, window, cx| {
            view.follow_served(Some("s".into()));
            view.backend.pending_session = Some(file);
            view.start(window, cx);
        });
        let named = within(|| {
            cx.run_until_parked();
            view.read_with(cx, |view, _| view.session_name.is_some())
        });
        assert!(named, "its agent did not start");
        view.update_in(cx, super::SessionView::restart_for_update);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < until {
            cx.run_until_parked();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(log(&dir).len(), 2, "the first start and the change's");
        stop(&view, cx);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A prompt sent while a tab with a restart due wakes its session isn't
    /// cut: the restart waits for its turn.
    #[cfg(unix)]
    #[gpui::test]
    fn a_due_restart_waits_for_a_prompt_already_sent(cx: &mut gpui::TestAppContext) {
        use crate::features::remote::{get, reconnect};
        use gentle_core::remote_machines::THIS_MACHINE;
        use pi_rpc::remote::relay::{self, SessionInfo};
        use std::io::{BufRead as _, Write as _};

        let dir = temp_dir("due-prompt");
        let name = "a_due_restart_waits_for_a_prompt_already_sent";
        let Some((view, cx)) = tab_with_the_server_down(name, &dir, cx) else {
            return;
        };
        let file = dir.join("one.jsonl");
        view.update_in(cx, |view, window, cx| {
            view.follow_served(Some("running".into()));
            view.backend.pending_session = Some(file.clone());
            view.start(window, cx);
        });
        fails_with(&view, "down.", cx);
        view.update_in(cx, super::SessionView::reload_models);
        fails_with(&view, "down.", cx);
        let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        let connection = pi_rpc::remote::Connection::plain(
            pi_rpc::remote::Stream::Unix(ours),
            "this machine".into(),
        )
        .unwrap();
        let (sent, server) = std::sync::mpsc::channel::<String>();
        let mut answers = theirs.try_clone().unwrap();
        let listed = file.display().to_string();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(theirs).lines() {
                let Ok(line) = line else { break };
                let message: serde_json::Value = serde_json::from_str(&line).unwrap_or_default();
                let kind = message["type"].as_str().unwrap_or_default();
                let answer = match kind {
                    "list" => relay::sessions(&[SessionInfo {
                        session_file: Some(listed.clone()),
                        ..SessionInfo::named("running", "running")
                    }]),
                    // It wakes: its snapshot comes after the prompt.
                    _ if message["command"]["type"] == "prompt" => {
                        let _ = sent.send("prompt".into());
                        relay::snapshot(
                            "running",
                            serde_json::json!([]),
                            serde_json::json!({"sessionId": "running", "sessionFile": listed,
                                "isStreaming": false}),
                            Vec::new(),
                        )
                    }
                    "attach" | "restart" => {
                        let _ = sent.send(kind.into());
                        continue;
                    }
                    _ => continue,
                };
                let _ = writeln!(answers, "{answer}");
            }
        });
        cx.update(|_, cx| reconnect(THIS_MACHINE, Some(connection), &serde_json::json!({}), cx));
        assert!(within(|| {
            cx.run_until_parked();
            cx.update(|_, cx| get(cx).unwrap().machines()[0].sessions_known())
        }));
        view.update_in(cx, |view, window, cx| view.retry_start(window, cx));
        assert_eq!(first_asked(&server, cx), "attach");
        assert!(within(|| {
            cx.run_until_parked();
            view.read_with(cx, |view, _| view.backend.is_ready())
        }));
        view.update_in(cx, |view, window, cx| {
            let text = "hello there";
            view.composer
                .update(cx, |composer, cx| composer.set_value(text, window, cx));
            view.submit(window, cx);
        });
        assert_eq!(first_asked(&server, cx), "prompt");
        assert!(within(|| {
            cx.run_until_parked();
            view.read_with(cx, |view, _| !view.awaiting_workspace_snapshot)
        }));
        assert_eq!(server.try_recv().ok(), None, "the prompt was cut");
        // Its turn ends, and the change is applied.
        for event in ["agent_start", "agent_settled"] {
            let event = serde_json::json!({"type": event});
            view.update_in(cx, |view, window, cx| {
                view.handle_batch([pi_rpc::Incoming::Event(event)], window, cx)
            });
        }
        assert_eq!(first_asked(&server, cx), "restart");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A tab renamed before its first message has a title and no file: it
    /// opens empty once its server is gone, asleep or started afresh.
    #[cfg(unix)]
    #[gpui::test]
    fn a_renamed_conversation_never_written_opens_empty(cx: &mut gpui::TestAppContext) {
        use pi_rpc::remote::relay::SessionInfo;

        let dir = temp_dir("renamed-empty");
        let name = "a_renamed_conversation_never_written_opens_empty";
        let Some((view, cx)) = tab_with_the_server_down(name, &dir, cx) else {
            return;
        };
        // Its project has no conversation yet, so no folder either.
        let file = dir.join("project/never.jsonl");
        let asleep = SessionInfo {
            hibernated: true,
            ..SessionInfo::named("one", "one")
        };
        let opens = format!("open  {}", file.display());
        for (listed, asks) in [
            (Vec::new(), opens.as_str()),
            (vec![asleep], "attach one"),
            (vec![SessionInfo::named("one", "one")], "attach one"),
        ] {
            let server = serve(listed, cx);
            view.update_in(cx, |view, window, cx| {
                view.set_restored_title(Some("Plan".into()), cx);
                view.follow_served(Some("one".into()));
                view.backend.pending_session = Some(file.clone());
                view.start(window, cx);
            });
            assert_eq!(first_asked(&server, cx), asks);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The restart due once a tab followed its session, when that fails, is
    /// still due when tried again.
    #[cfg(unix)]
    #[gpui::test]
    fn a_due_restart_that_failed_is_still_due(cx: &mut gpui::TestAppContext) {
        use crate::features::remote::{MachineState, set_this_machine};
        use pi_rpc::remote::relay::SessionInfo;

        let dir = temp_dir("due-failed");
        let name = "a_due_restart_that_failed_is_still_due";
        let Some((view, cx)) = tab_with_the_server_down(name, &dir, cx) else {
            return;
        };
        let file = dir.join("one.jsonl");
        view.update_in(cx, |view, window, cx| {
            view.follow_served(Some("running".into()));
            view.backend.pending_session = Some(file.clone());
            view.start(window, cx);
        });
        fails_with(&view, "down.", cx);
        view.update_in(cx, super::SessionView::reload_models);
        fails_with(&view, "down.", cx);
        let (_server, _says) = serve_running(&file, true, cx);
        view.update_in(cx, |view, window, cx| view.retry_start(window, cx));
        assert!(within(|| {
            cx.run_until_parked();
            view.read_with(cx, |view, _| view.is_running())
        }));
        cx.update(|_, cx| set_this_machine(MachineState::Refused("down.".into()), cx));
        let settled = serde_json::json!({"type": "agent_settled"});
        view.update_in(cx, |view, window, cx| {
            view.handle_batch([pi_rpc::Incoming::Event(settled)], window, cx)
        });
        fails_with(&view, "down.", cx);
        let server = serve(vec![SessionInfo::named("running", "running")], cx);
        view.update_in(cx, |view, window, cx| view.retry_start(window, cx));
        let restarts = format!("restart running {}", file.display());
        assert_eq!(first_asked(&server, cx), restarts);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A conversation is known to have had messages once its file is seen
    /// here, as it starts or once a turn ended, or its session tells them. It
    /// is known while the tab is on that file, there or not, and of no other.
    #[cfg(unix)]
    #[gpui::test]
    fn a_conversation_is_marked_once_its_file_is_seen(cx: &mut gpui::TestAppContext) {
        let dir = temp_dir("marked");
        let name = "a_conversation_is_marked_once_its_file_is_seen";
        let Some((view, cx)) = tab_with_the_server_down(name, &dir, cx) else {
            return;
        };
        let marked = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            view.read_with(cx, |view, _| view.had_messages())
        };
        let turns_to = |file: &std::path::Path, cx: &mut gpui::VisualTestContext| {
            let state = serde_json::json!({"sessionFile": file});
            view.update(cx, |view, cx| view.apply_session_file(&state, cx));
        };
        let event = |kind: &str, cx: &mut gpui::VisualTestContext| {
            let event = serde_json::json!({"type": kind});
            view.update_in(cx, |view, window, cx| {
                view.handle_batch([pi_rpc::Incoming::Event(event)], window, cx)
            });
        };
        let first = dir.join("first.jsonl");
        turns_to(&first, cx);
        event("agent_start", cx);
        assert!(!marked(cx), "nothing was written yet");
        std::fs::write(&first, "").unwrap();
        event("agent_settled", cx);
        assert!(marked(cx), "its first turn ended");
        std::fs::remove_file(&first).unwrap();
        turns_to(&first, cx);
        assert!(marked(cx), "its file went");

        let second = dir.join("second.jsonl");
        turns_to(&second, cx);
        assert!(!marked(cx), "another conversation, not written yet");
        let said = |messages: serde_json::Value, streaming: bool| {
            serde_json::json!({"type": pi_rpc::remote::SNAPSHOT, "messages": messages,
                "state": {"sessionId": "s", "sessionFile": second, "isStreaming": streaming}})
        };
        let answered = serde_json::json!([{"role": "user", "content": "hello"},
            {"role": "assistant", "content": [{"type": "text", "text": "hi"}]}]);
        for (messages, streaming, expected) in [
            (serde_json::json!([]), false, false),
            (answered.clone(), true, false),
            (answered, false, true),
        ] {
            view.update(cx, |view, cx| {
                view.awaiting_workspace_snapshot = true;
                view.apply_snapshot(&said(messages, streaming), cx);
            });
            assert_eq!(marked(cx), expected, "what its session told");
        }
        view.update_in(cx, |view, window, cx| {
            view.change_cwd(dir.clone(), window, cx)
        });
        assert!(!marked(cx), "another folder starts another one");

        let one = dir.join("one.jsonl");
        let server = serve(Vec::new(), cx);
        view.update_in(cx, |view, window, cx| {
            view.backend.pending_session = Some(one.clone());
            view.start(window, cx);
        });
        assert_eq!(first_asked(&server, cx), format!("open  {}", one.display()));
        assert!(marked(cx), "seen as it starts");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A conversation that had messages and whose file was deleted or moved is
    /// said, in a tab and in a canvas, with every folder there and also from
    /// the Command center; it opens once it is back, with what was written to
    /// it. One the tab went on to and was never written opens empty.
    #[cfg(unix)]
    #[gpui::test]
    fn a_deleted_conversation_is_said_and_opens_once_back(cx: &mut gpui::TestAppContext) {
        use pi_rpc::remote::relay::SessionInfo;

        let dir = temp_dir("deleted");
        let name = "a_deleted_conversation_is_said_and_opens_once_back";
        let Some((view, cx)) = tab_with_the_server_down(name, &dir, cx) else {
            return;
        };
        let file = dir.join("deleted.jsonl");
        let said = file.display().to_string();
        let restored = |marked: &std::path::Path, cx: &mut gpui::VisualTestContext| {
            view.update_in(cx, |view, window, cx| {
                view.session_file = None;
                view.follow_served(Some("one".into()));
                view.keep_had_messages(Some(marked.to_path_buf()));
                view.backend.pending_session = Some(file.clone());
                view.start(window, cx);
            });
        };
        for canvas in [false, true] {
            if canvas {
                view.update(cx, |view, _| view.set_canvas(dir.join("canvas.json")));
            }
            for listed in [Vec::new(), vec![SessionInfo::named("one", "one")]] {
                for again in [
                    super::SessionView::retry_start,
                    super::SessionView::restart_stopped,
                    super::SessionView::start_again,
                ] {
                    let server = serve(listed.clone(), cx);
                    restored(&file, cx);
                    fails_with(&view, &said, cx);
                    view.update_in(cx, again);
                    fails_with(&view, &said, cx);
                    view.read_with(cx, |view, _| {
                        assert_eq!(view.conversation_here().0, Some(file.clone()));
                        assert!(view.had_messages(), "it is saved as one that had them");
                    });
                    assert!(server.try_recv().is_err(), "another one was opened");
                    std::fs::write(&file, "").unwrap();
                    view.update_in(cx, again);
                    assert_eq!(first_asked(&server, cx), format!("open  {said}"));
                    std::fs::remove_file(&file).unwrap();
                }
            }
            let server = serve(Vec::new(), cx);
            restored(&dir.join("left.jsonl"), cx);
            assert_eq!(first_asked(&server, cx), format!("open  {said}"));
        }

        // Written to from the Command center before its tab was shown.
        let server = serve(Vec::new(), cx);
        view.update_in(cx, |view, window, cx| {
            view.backend.started = false;
            view.backend.status = super::BackendStatus::Starting;
            view.session_file = None;
            view.keep_had_messages(Some(file.clone()));
            view.backend.pending_session = Some(file.clone());
            assert!(view.send_message("go on", window, cx).is_ok());
        });
        fails_with(&view, &said, cx);
        view.read_with(cx, |view, _| assert!(view.holds_message()));
        std::fs::write(&file, "").unwrap();
        view.update_in(cx, super::SessionView::start_again);
        assert_eq!(first_asked(&server, cx), format!("open  {said}"));
        view.read_with(cx, |view, _| assert!(view.holds_message()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The same where the app runs the agent itself, with the file as
    /// `--session`: its path was seen from this computer.
    #[cfg(unix)]
    #[gpui::test]
    fn a_deleted_conversation_is_said_by_a_command_backend_too(cx: &mut gpui::TestAppContext) {
        let dir = temp_dir("deleted-direct");
        let program = args_launcher(&dir);
        let file = dir.join("one.jsonl");
        let said = file.display().to_string();
        cx.executor().allow_parking();
        let (view, cx) = tab_on(&program, cx);
        view.update_in(cx, |view, window, cx| {
            view.keep_had_messages(Some(file.clone()));
            view.backend.pending_session = Some(file.clone());
            view.start(window, cx);
        });
        fails_with(&view, &said, cx);
        view.update_in(cx, super::SessionView::restart_stopped);
        fails_with(&view, &said, cx);
        assert_eq!(log(&dir), Vec::<String>::new(), "an agent started");
        std::fs::write(&file, "").unwrap();
        view.update_in(cx, super::SessionView::restart_stopped);
        let resumes = format!("--session {said}");
        assert!(within(|| {
            cx.run_until_parked();
            log(&dir).iter().any(|line| line.contains(&resumes))
        }));
        stop(&view, cx);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The title a tab was saved with goes when the first snapshot names
    /// another file, and stays when it is the same one.
    #[cfg(unix)]
    #[gpui::test]
    fn the_saved_title_goes_with_its_conversation(cx: &mut gpui::TestAppContext) {
        let dir = temp_dir("title-file");
        let name = "the_saved_title_goes_with_its_conversation";
        let Some((view, cx)) = tab_with_the_server_down(name, &dir, cx) else {
            return;
        };
        let one = dir.join("one.jsonl");
        for (now, title) in [
            (one.clone(), Some("Saved".to_string())),
            (dir.join("two.jsonl"), None),
        ] {
            let (server, _says) = serve_running(&now, false, cx);
            view.update_in(cx, |view, window, cx| {
                view.session_file = None;
                view.follow_served(Some("running".into()));
                view.backend.pending_session = Some(one.clone());
                view.set_restored_title(Some("Saved".into()), cx);
                view.start(window, cx);
            });
            assert_eq!(first_asked(&server, cx), "attach running");
            assert!(within(|| {
                cx.run_until_parked();
                view.read_with(cx, |view, _| {
                    view.backend.is_ready() && !view.awaiting_workspace_snapshot
                })
            }));
            view.read_with(cx, |view, _| {
                assert_eq!(view.session_file(), Some(now.clone()));
                assert_eq!(view.named_title(), title, "{}", now.display());
            });
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// This machine's server from here on, its session `running` on `file`:
    /// it only tells what it is asked, with the id of a prompt or a command,
    /// and the test says the rest.
    #[cfg(unix)]
    fn serve_by_hand(
        file: &std::path::Path,
        cx: &mut gpui::VisualTestContext,
    ) -> (
        std::sync::mpsc::Receiver<String>,
        std::os::unix::net::UnixStream,
    ) {
        use crate::features::remote::{get, reconnect};
        use gentle_core::remote_machines::THIS_MACHINE;
        use pi_rpc::remote::relay::{self, SessionInfo};
        use std::io::{BufRead as _, Write as _};

        let (ours, theirs) = std::os::unix::net::UnixStream::pair().unwrap();
        let connection = pi_rpc::remote::Connection::plain(
            pi_rpc::remote::Stream::Unix(ours),
            "this machine".into(),
        )
        .unwrap();
        let (sent, received) = std::sync::mpsc::channel();
        let (says, mut answers) = (theirs.try_clone().unwrap(), theirs.try_clone().unwrap());
        let file = file.display().to_string();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(theirs).lines() {
                let Ok(line) = line else { break };
                let message: serde_json::Value = serde_json::from_str(&line).unwrap_or_default();
                let kind = message["type"].as_str().unwrap_or_default();
                let command = message["command"]["type"].as_str().unwrap_or_default();
                if kind == "list" {
                    let listed = relay::sessions(&[SessionInfo {
                        session_file: Some(file.clone()),
                        ..SessionInfo::named("running", "running")
                    }]);
                    let _ = writeln!(answers, "{listed}");
                } else if ["attach", "restart", "open"].contains(&kind) {
                    let _ = sent.send(kind.to_string());
                } else if ["prompt", "bash"].contains(&command) {
                    let id = message["id"].as_str().unwrap_or_default();
                    let _ = sent.send(format!("{command} {id}"));
                }
            }
        });
        cx.update(|_, cx| reconnect(THIS_MACHINE, Some(connection), &serde_json::json!({}), cx));
        assert!(within(|| {
            cx.run_until_parked();
            cx.update(|_, cx| get(cx).unwrap().machines()[0].sessions_known())
        }));
        (received, says)
    }

    /// A tab with a changed setting due, `typed` in it before the first
    /// snapshot of its session: the restart waits, and once the agent
    /// `answers`, which starts no turn, it follows. Once.
    #[cfg(unix)]
    fn restarts_once_answered(
        name: &str,
        typed: &[&str],
        messages: serde_json::Value,
        answers: serde_json::Value,
        cx: &mut gpui::TestAppContext,
    ) {
        use pi_rpc::remote::relay;
        use std::io::Write as _;

        let dir = temp_dir(name);
        let Some((view, cx)) = tab_with_the_server_down(name, &dir, cx) else {
            return;
        };
        let file = dir.join("one.jsonl");
        view.update_in(cx, |view, window, cx| {
            view.follow_served(Some("running".into()));
            view.backend.pending_session = Some(file.clone());
            view.start(window, cx);
        });
        fails_with(&view, "down.", cx);
        view.update_in(cx, super::SessionView::reload_models);
        fails_with(&view, "down.", cx);
        let (server, mut says) = serve_by_hand(&file, cx);
        view.update_in(cx, super::SessionView::retry_start);
        assert_eq!(first_asked(&server, cx), "attach");
        assert!(within(|| {
            cx.run_until_parked();
            view.read_with(cx, |view, _| view.backend.is_ready())
        }));
        let ids: Vec<_> = typed
            .iter()
            .map(|text| {
                view.update_in(cx, |view, window, cx| {
                    view.composer
                        .update(cx, |composer, cx| composer.set_value(*text, window, cx));
                    view.submit(window, cx);
                });
                let asked = first_asked(&server, cx);
                let (_, id) = asked.split_once(' ').expect("what was typed");
                id.to_string()
            })
            .collect();
        let state = serde_json::json!({"sessionId": "running", "sessionFile": file,
            "isStreaming": false});
        let snapshot = relay::snapshot("running", messages, state, Vec::new());
        let quiet = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            std::thread::sleep(std::time::Duration::from_millis(50));
            cx.run_until_parked();
            server.try_recv().ok()
        };
        let told = |cx: &mut gpui::VisualTestContext| {
            within(|| {
                cx.run_until_parked();
                view.read_with(cx, |view, _| {
                    view.backend.is_ready() && !view.awaiting_workspace_snapshot
                })
            })
        };
        writeln!(says, "{snapshot}").unwrap();
        assert!(told(cx), "{typed:?} was cut");
        for id in &ids {
            assert_eq!(quiet(cx), None, "{typed:?} was cut");
            let answer = relay::response("running", id, answers.clone());
            writeln!(says, "{answer}").unwrap();
            // The end of one brings nothing else to look at: this does.
            let event = serde_json::json!({"type": "session_info_changed", "name": "x"});
            writeln!(says, "{}", relay::event("running", event)).unwrap();
        }
        assert_eq!(first_asked(&server, cx), "restart");
        assert_eq!(first_asked(&server, cx), "attach");
        writeln!(says, "{snapshot}").unwrap();
        assert!(told(cx));
        assert_eq!(quiet(cx), None, "it started again twice");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A `!command` typed in a tab with a restart due isn't cut: the restart
    /// follows once it ends, and once the last of several does.
    #[cfg(unix)]
    #[gpui::test]
    fn a_due_restart_waits_for_a_command_already_running(cx: &mut gpui::TestAppContext) {
        restarts_once_answered(
            "a_due_restart_waits_for_a_command_already_running",
            &["!sleep 1", "!sleep 2"],
            serde_json::json!([]),
            serde_json::json!({"type": "response", "success": true,
                "data": {"exitCode": 0, "output": ""}}),
            cx,
        );
    }

    /// The same when the snapshot brings a conversation, which replaces what
    /// the tab shows, the running command with it.
    #[cfg(unix)]
    #[gpui::test]
    fn a_due_restart_waits_for_a_command_no_longer_shown(cx: &mut gpui::TestAppContext) {
        restarts_once_answered(
            "a_due_restart_waits_for_a_command_no_longer_shown",
            &["!sleep 1"],
            serde_json::json!([{"role": "user", "content": "hello"}]),
            serde_json::json!({"type": "response", "success": true,
                "data": {"exitCode": 0, "output": ""}}),
            cx,
        );
    }

    /// A prompt the agent refuses starts no turn whose end would bring the
    /// restart that waited for it.
    #[cfg(unix)]
    #[gpui::test]
    fn a_due_restart_follows_a_refused_prompt(cx: &mut gpui::TestAppContext) {
        restarts_once_answered(
            "a_due_restart_follows_a_refused_prompt",
            &["hello there"],
            serde_json::json!([]),
            serde_json::json!({"type": "response", "success": false, "error": "No API key"}),
            cx,
        );
    }

    /// How many agents a launcher of `dir` started.
    #[cfg(unix)]
    fn starts(dir: &std::path::Path) -> usize {
        let log = log(dir);
        log.iter().filter(|line| line.starts_with("rpc")).count()
    }

    /// Let the tab's timers and its agent run, for `time` of the clock on the
    /// wall too, which is the one a prompt acknowledged is measured by.
    #[cfg(unix)]
    fn runs_for(time: std::time::Duration, cx: &mut gpui::VisualTestContext) {
        let step = std::time::Duration::from_millis(50);
        let until = std::time::Instant::now() + time;
        while std::time::Instant::now() < until {
            cx.executor().advance_clock(step);
            cx.run_until_parked();
            std::thread::sleep(step);
        }
    }

    /// A command that starts no turn is acknowledged and nothing follows:
    /// the ticker sees that it is over, and the restart due comes then, once.
    #[cfg(unix)]
    #[gpui::test]
    fn a_due_restart_follows_a_command_that_starts_no_turn(cx: &mut gpui::TestAppContext) {
        use gpui_kit::AppContext as _;

        let dir = temp_dir("due-quiet");
        let program = args_launcher(&dir);
        // It answers prompts, and only them.
        let answers = r#"while IFS= read -r line; do
  case "$line" in *'"type":"prompt"'*)
    id=$(printf '%s' "$line" | /usr/bin/sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
    printf '{"type":"response","id":"%s","success":true,"data":{}}\n' "$id" ;;
  esac
done"#;
        let script = std::fs::read_to_string(&program).unwrap();
        let script = script.replace("exec cat > /dev/null", answers);
        std::fs::write(&program, script).unwrap();
        cx.executor().allow_parking();
        let (shown, cx) = tab_on(&program, cx);
        // In a tab not shown: drawing it would see that the command is over.
        let view = cx.update(|window, cx| {
            let runs_on = shown.read(cx).runs_on.clone();
            cx.new(|cx| {
                let mut view = super::SessionView::new(dir.clone(), None, window, cx, false);
                view.runs_on = runs_on;
                view
            })
        });
        view.update_in(cx, |view, window, cx| {
            view.backend.pending_prompt = Some("/quiet".into());
            view.start(window, cx);
        });
        assert!(within(|| {
            cx.run_until_parked();
            starts(&dir) == 1 && view.read_with(cx, |view, _| view.busy())
        }));
        view.update(cx, |view, _| view.backend.restart_pending = true);
        runs_for(std::time::Duration::from_millis(700), cx);
        assert_eq!(starts(&dir), 1, "the command was cut");
        assert!(within(|| {
            runs_for(std::time::Duration::from_millis(100), cx);
            starts(&dir) == 2
        }));
        runs_for(std::time::Duration::from_secs(2), cx);
        assert_eq!(starts(&dir), 2, "it started again twice");
        stop(&view, cx);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A restart due while setup installs waits for it with its agent as it
    /// was: what that one says is applied whole, and a turn it began
    /// meanwhile ends before the restart, which comes once.
    #[cfg(unix)]
    #[gpui::test]
    fn a_due_restart_waits_for_setup_with_its_agent_running(cx: &mut gpui::TestAppContext) {
        let dir = temp_dir("due-setup");
        let program = args_launcher(&dir);
        cx.executor().allow_parking();
        let (view, cx) = tab_on(&program, cx);
        view.update_in(cx, |view, window, cx| view.start(window, cx));
        assert!(within(|| {
            cx.run_until_parked();
            starts(&dir) == 1 && view.read_with(cx, |view, _| view.backend.is_ready())
        }));
        let setup = cx.update(|_, cx| crate::features::onboarding::hold_setup(cx));
        let named = |name: &str| {
            let event = serde_json::json!({"type": "session_info_changed", "name": name});
            pi_rpc::Incoming::Event(event)
        };
        let says = |kind: &str| pi_rpc::Incoming::Event(serde_json::json!({"type": kind}));
        view.update_in(cx, |view, window, cx| {
            view.backend.restart_pending = true;
            view.handle_batch([named("a"), named("b")], window, cx);
            assert_eq!(
                view.named_title().as_deref(),
                Some("b"),
                "the rest was lost"
            );
            view.handle_batch([named("c"), named("d"), says("agent_start")], window, cx);
            assert_eq!(
                view.named_title().as_deref(),
                Some("d"),
                "the rest was lost"
            );
            assert!(view.is_running());
        });
        drop(setup);
        runs_for(super::SETUP_POLL * 3, cx);
        assert_eq!(starts(&dir), 1, "its turn was cut");
        view.update_in(cx, |view, window, cx| {
            view.handle_batch([says("agent_settled")], window, cx)
        });
        assert!(within(|| {
            cx.run_until_parked();
            starts(&dir) == 2
        }));
        // With nothing under way it comes by itself once setup is done.
        let setup = cx.update(|_, cx| crate::features::onboarding::hold_setup(cx));
        view.update_in(cx, |view, window, cx| {
            view.backend.restart_pending = true;
            view.handle_batch([named("a")], window, cx);
        });
        cx.executor().advance_clock(super::SETUP_POLL);
        cx.run_until_parked();
        assert!(view.read_with(cx, |view, _| view.backend.restart_pending));
        // What its agent says meanwhile doesn't begin the wait again.
        cx.executor().advance_clock(super::SETUP_POLL * 4 / 5);
        view.update_in(cx, |view, window, cx| {
            view.handle_batch([named("b")], window, cx)
        });
        drop(setup);
        cx.executor().advance_clock(super::SETUP_POLL / 5);
        let restarted = within(|| {
            cx.run_until_parked();
            starts(&dir) == 3
        });
        assert!(restarted, "once setup was done");
        runs_for(super::SETUP_POLL * 3, cx);
        assert_eq!(starts(&dir), 3, "it started again twice");
        stop(&view, cx);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A launcher whose agent takes what it is told and never answers.
    #[cfg(unix)]
    fn deaf_launcher(dir: &std::path::Path) -> std::path::PathBuf {
        let program = args_launcher(dir);
        let script = std::fs::read_to_string(&program).unwrap();
        let reads = "while IFS= read -r line; do :; done";
        let script = script.replace("exec cat > /dev/null", reads);
        std::fs::write(&program, script).unwrap();
        program
    }

    /// A prompt just sent, or a `!command`, isn't cut by a change of settings.
    #[cfg(unix)]
    #[gpui::test]
    fn a_change_waits_for_what_is_under_way(cx: &mut gpui::TestAppContext) {
        cx.executor().allow_parking();
        for (name, sent) in [("due-sent", "hello there"), ("due-shell", "!sleep 30")] {
            let dir = temp_dir(name);
            let program = deaf_launcher(&dir);
            let (view, cx) = tab_on(&program, cx);
            view.update_in(cx, |view, window, cx| view.start(window, cx));
            assert!(within(|| {
                cx.run_until_parked();
                starts(&dir) == 1 && view.read_with(cx, |view, _| view.backend.is_ready())
            }));
            view.update_in(cx, |view, window, cx| {
                view.run_text(sent.into(), cx);
                assert!(view.stoppable(), "{sent}");
                view.reload_models(window, cx);
            });
            runs_for(std::time::Duration::from_millis(300), cx);
            view.read_with(cx, |view, _| {
                assert!(view.stoppable(), "{sent} was cut");
                assert!(view.backend.restart_pending, "{sent}");
            });
            assert_eq!(starts(&dir), 1, "{sent} was cut");
            view.update(cx, |view, _| view.backend.restart_pending = false);
            stop(&view, cx);
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// The same for `/reload`, asked by hand.
    #[cfg(unix)]
    #[gpui::test]
    fn a_reload_waits_for_what_is_under_way(cx: &mut gpui::TestAppContext) {
        let dir = temp_dir("reload-shell");
        let program = deaf_launcher(&dir);
        cx.executor().allow_parking();
        let (view, cx) = tab_on(&program, cx);
        started_with_a_conversation(&view, &dir, cx);
        view.update(cx, |view, cx| {
            view.run_text("!sleep 30".into(), cx);
            view.reload(cx);
        });
        runs_for(std::time::Duration::from_millis(300), cx);
        assert_eq!(starts(&dir), 1, "the command was cut");
        assert!(view.read_with(cx, |view, _| view.backend.restart_pending));
        view.update(cx, |view, _| view.backend.restart_pending = false);
        stop(&view, cx);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    fn started_with_a_conversation(
        view: &gpui_kit::Entity<super::SessionView>,
        dir: &std::path::Path,
        cx: &mut gpui::VisualTestContext,
    ) {
        view.update_in(cx, |view, window, cx| view.start(window, cx));
        assert!(within(|| {
            cx.run_until_parked();
            starts(dir) == 1 && view.read_with(cx, |view, _| view.backend.is_ready())
        }));
        view.update(cx, |view, cx| view.note("said before".into(), cx));
    }

    /// What the agent says of a background job, as an event.
    fn job(status: &str) -> pi_rpc::Incoming {
        let details = serde_json::json!({"gentleJobs": {"jobId": 7, "status": status}});
        pi_rpc::Incoming::Event(serde_json::json!({
            "type": "message_end", "message": {"role": "custom", "details": details},
        }))
    }

    /// What it says of a subagent, as its widget.
    fn subagent(status: &str) -> pi_rpc::Incoming {
        let task =
            serde_json::json!({"summary": {"id": "t1", "agent": "explore", "status": status}});
        let widget = serde_json::json!({
            "schema": "gentle-agents.activity/v1", "summary": {}, "tasks": [task],
        });
        pi_rpc::Incoming::Ui(pi_rpc::UiRequest {
            id: "w".into(),
            timeout: None,
            method: pi_rpc::UiMethod::SetWidget {
                key: "gentle-agents".into(),
                lines: Some(vec![widget.to_string()]),
                placement: None,
            },
        })
    }

    /// A restart ends the jobs and subagents left running behind an idle
    /// conversation: one a change of settings asks for waits for them.
    #[cfg(unix)]
    #[gpui::test]
    fn a_change_waits_for_the_work_left_in_the_background(cx: &mut gpui::TestAppContext) {
        cx.executor().allow_parking();
        type Says = fn(&str) -> pi_rpc::Incoming;
        for (name, says, over) in [
            ("behind-job", job as Says, "exited"),
            ("behind-agent", subagent as Says, "completed"),
        ] {
            let dir = temp_dir(name);
            let program = deaf_launcher(&dir);
            let (view, cx) = tab_on(&program, cx);
            started_with_a_conversation(&view, &dir, cx);
            view.update_in(cx, |view, window, cx| {
                view.handle_batch([says("running")], window, cx);
                assert!(!view.stoppable(), "its conversation is idle");
                view.reload_models(window, cx);
            });
            runs_for(std::time::Duration::from_millis(300), cx);
            assert_eq!(starts(&dir), 1, "{name}: it was ended");
            assert!(view.read_with(cx, |view, _| view.backend.restart_pending));
            view.update_in(cx, |view, window, cx| {
                view.handle_batch([says(over)], window, cx)
            });
            assert!(
                within(|| {
                    cx.run_until_parked();
                    starts(&dir) == 2
                }),
                "{name}: over, the change came"
            );
            stop(&view, cx);
            std::fs::remove_dir_all(&dir).unwrap();
        }
    }

    /// Work over, a change is made at once; asked by hand, a restart doesn't
    /// wait for what runs behind.
    #[cfg(unix)]
    #[gpui::test]
    fn only_a_change_waits_and_only_for_what_runs(cx: &mut gpui::TestAppContext) {
        let dir = temp_dir("behind-hand");
        let program = deaf_launcher(&dir);
        cx.executor().allow_parking();
        let (view, cx) = tab_on(&program, cx);
        started_with_a_conversation(&view, &dir, cx);
        let restarted = |count: usize, cx: &mut gpui::VisualTestContext| {
            within(|| {
                cx.run_until_parked();
                starts(&dir) == count && view.read_with(cx, |view, _| view.backend.is_ready())
            })
        };
        view.update_in(cx, |view, window, cx| {
            view.handle_batch([job("exited"), subagent("completed")], window, cx);
            view.reload_models(window, cx);
        });
        assert!(restarted(2, cx), "nothing ran");
        view.update_in(cx, |view, window, cx| {
            view.note("said before".into(), cx);
            view.handle_batch([job("running")], window, cx);
            view.reload_models(window, cx);
        });
        runs_for(std::time::Duration::from_millis(200), cx);
        assert_eq!(starts(&dir), 2, "the change waits");
        view.update(cx, |view, cx| view.reload(cx));
        assert!(restarted(3, cx), "asked by hand, it comes now");
        stop(&view, cx);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Work nobody told anything more of doesn't keep a change waiting for
    /// ever: an older Shell may never say that it ended.
    #[cfg(unix)]
    #[gpui::test]
    fn work_nobody_speaks_of_any_more_stops_holding_a_change(cx: &mut gpui::TestAppContext) {
        let dir = temp_dir("behind-stale");
        let program = deaf_launcher(&dir);
        cx.executor().allow_parking();
        let (view, cx) = tab_on(&program, cx);
        started_with_a_conversation(&view, &dir, cx);
        view.update_in(cx, |view, window, cx| {
            view.handle_batch([subagent("running")], window, cx);
            view.reload_models(window, cx);
        });
        runs_for(std::time::Duration::from_millis(300), cx);
        assert_eq!(starts(&dir), 1, "it was ended");
        let half = super::UNCONFIRMED_WORK / 2 + super::WORK_POLL;
        cx.executor().advance_clock(half);
        cx.run_until_parked();
        // Heard of again, its time starts over.
        view.update_in(cx, |view, window, cx| {
            view.handle_batch([subagent("running")], window, cx)
        });
        cx.executor().advance_clock(half);
        cx.run_until_parked();
        assert_eq!(starts(&dir), 1, "it was spoken of");
        cx.executor().advance_clock(half);
        assert!(within(|| {
            cx.run_until_parked();
            starts(&dir) == 2
        }));
        stop(&view, cx);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
