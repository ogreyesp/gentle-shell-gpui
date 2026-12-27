//! Where everything of a folder is read and written.

use std::path::{Path, PathBuf};

use gentle_core::project_inventory::json_edit::Doc;
use gentle_core::project_inventory::reasons::{Cause, Problem, Refusal};
use gentle_core::sessions::ProjectCwds;
use pi_rpc::Homes;

pub(super) struct Place {
    /// The folder agents run in, by its real path, as they see it.
    pub folder: PathBuf,
    /// Pi's home (`<agent>`).
    pub agent: PathBuf,
    /// The person's own.
    pub home: PathBuf,
    /// Gentle Shell's package, which its launcher gives every agent.
    pub shell: Option<PathBuf>,
    /// How the folder's conversations spell it.
    pub cwds: Vec<ProjectCwds>,
}

impl Place {
    /// Finding Gentle Shell's package runs the login shell the first time it
    /// is asked in this process.
    pub fn here(folder: &Path, homes: &Homes) -> Self {
        let shell = pi_rpc::resolve_backend(folder)
            .ok()
            .and_then(|spec| pi_rpc::gentle_pi_root(&spec));
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
        let backend = crate::features::backend::for_tab(folder);
        Self::new(folder, homes, home, shell, &backend)
    }

    pub fn new(
        folder: &Path,
        homes: &Homes,
        home: PathBuf,
        shell: Option<PathBuf>,
        backend: &gentle_core::backend::Backend,
    ) -> Self {
        let there = real(folder);
        let mut cwds = vec![ProjectCwds::new(&there, backend)];
        if there != folder {
            cwds.push(ProjectCwds::new(folder, backend));
        }
        Self {
            folder: there,
            agent: homes.agent.clone(),
            home,
            // Its launcher gives it by the path Node started it from, the
            // real one.
            shell: shell.map(|shell| real(&shell)),
            cwds,
        }
    }

    pub fn dot_pi(&self) -> PathBuf {
        self.folder.join(".pi")
    }

    /// The user's file `name`, or the project's.
    pub fn file(&self, name: &str, project: bool) -> PathBuf {
        if project {
            self.dot_pi().join(name)
        } else {
            self.agent.join(name)
        }
    }

    /// Where the paths in the user's settings, or the project's, count from.
    pub fn base(&self, project: bool) -> PathBuf {
        if project {
            self.dot_pi()
        } else {
            self.agent.clone()
        }
    }

    pub fn home_text(&self) -> String {
        gentle_core::project_inventory::patterns::posix(&self.home)
    }
}

/// `path` through its links; as it is when there is nothing there.
pub(super) fn real(path: &Path) -> PathBuf {
    dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// A JSON file of settings. None when there is none; the error is one that
/// can't be read, and holds nothing of it.
pub(super) fn read(path: &Path) -> Result<Option<(String, Doc)>, Unread> {
    match std::fs::read(path) {
        Ok(bytes) => String::from_utf8(bytes)
            .ok()
            .and_then(|text| Doc::parse(&text).map(|doc| (text, doc)))
            .map(Some)
            .ok_or(Unread::NotJson),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Unread::Refused(error.kind().into())),
    }
}

/// Why a file couldn't be read; which one, whoever asked knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Unread {
    NotJson,
    Refused(Cause),
}

impl Unread {
    /// For the row of `file`.
    pub fn problem(self, file: &str) -> Problem {
        match self {
            Self::NotJson => Problem::NotJson(file.into()),
            Self::Refused(cause) => Problem::Unreadable(file.into(), cause),
        }
    }

    /// For a change that needed `file`.
    pub fn refusal(self, file: &str) -> Refusal {
        match self {
            Self::NotJson => Refusal::NotJson(file.into()),
            Self::Refused(cause) => Refusal::Unreadable(file.into(), cause),
        }
    }
}
