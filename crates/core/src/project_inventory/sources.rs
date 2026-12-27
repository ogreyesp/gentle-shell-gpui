//! Where a package named in the settings is installed, and which entries name
//! the same one: Pi's `parseSource`, `getPackageIdentity` and install paths.

use std::path::{Component, Path, PathBuf};

/// A package as a `packages` entry names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Npm(String),
    Git { host: String, path: String },
    Local(String),
}

/// `text` as a path: `~` is `home`, a relative one counts from `base`, and
/// `.` and `..` are resolved without touching the disk.
pub fn resolve(text: &str, base: &Path, home: &Path) -> PathBuf {
    let text = text.trim();
    let path = match text.strip_prefix('~') {
        Some("") => home.to_path_buf(),
        Some(rest) if rest.starts_with('/') || cfg!(windows) && rest.starts_with('\\') => {
            home.join(&rest[1..])
        }
        _ => base.join(text),
    };
    let mut clean = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                clean.pop();
            }
            part => clean.push(part),
        }
    }
    clean
}

impl Source {
    pub fn parse(source: &str) -> Self {
        let source = source.trim();
        if let Some(spec) = source.strip_prefix("npm:") {
            let spec = spec.trim();
            // The `@` of a scope isn't the one of a version.
            let version = spec.get(1..).and_then(|rest| rest.find('@'));
            return Self::Npm(version.map_or(spec, |at| &spec[..at + 1]).to_string());
        }
        Self::git(source).unwrap_or_else(|| Self::Local(source.to_string()))
    }

    fn git(source: &str) -> Option<Self> {
        let marked = source
            .strip_prefix("git:")
            .filter(|rest| !rest.starts_with("//"));
        let url = marked.unwrap_or(source).trim();
        let (host, path) = if let Some((scheme, rest)) = url.split_once("://") {
            if !["http", "https", "ssh", "git"].contains(&scheme.to_ascii_lowercase().as_str()) {
                return None;
            }
            let (host, path) = rest.split_once('/')?;
            let host = host.rsplit('@').next().unwrap_or(host);
            (host.split(':').next().unwrap_or(host), path)
        } else {
            marked?;
            if let Some(rest) = url.strip_prefix("git@") {
                rest.split_once(':')?
            } else {
                match url.split_once('/')? {
                    (host, path) if host.contains('.') || host == "localhost" => (host, path),
                    // `owner/repo` is GitHub's.
                    _ => ("github.com", url),
                }
            }
        };
        let path = path.split(['@', '#']).next().unwrap_or(path);
        let path = path.trim_matches('/');
        let path = path.strip_suffix(".git").unwrap_or(path);
        let safe = path.contains('/') && !path.split('/').any(|part| part == "..");
        (safe && !host.is_empty()).then(|| Self::Git {
            host: host.to_string(),
            path: path.to_string(),
        })
    }

    /// Its folder. `base` is the agent's home for the user's packages and
    /// `.pi` for a project's.
    pub fn folder(&self, base: &Path, home: &Path) -> PathBuf {
        match self {
            Self::Npm(name) => resolve(name, &base.join("npm").join("node_modules"), home),
            Self::Git { host, path } => resolve(path, &base.join("git").join(host), home),
            Self::Local(path) => resolve(path, base, home),
        }
    }

    /// The same for two entries that name one package, whatever version,
    /// branch or protocol each asks for.
    pub fn identity(&self, base: &Path, home: &Path) -> String {
        match self {
            Self::Npm(name) => format!("npm:{name}"),
            Self::Git { host, path } => format!("git:{host}/{path}"),
            Self::Local(_) => format!("local:{}", self.folder(base, home).display()),
        }
    }

    /// The name a person knows it by.
    pub fn name(&self) -> String {
        match self {
            Self::Npm(name) => name.clone(),
            Self::Git { path, .. } | Self::Local(path) => path
                .rsplit(['/', '\\'])
                .find(|part| !matches!(*part, "" | "." | ".."))
                .unwrap_or(path)
                .to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(host: &str, path: &str) -> Source {
        Source::Git {
            host: host.into(),
            path: path.into(),
        }
    }

    #[test]
    fn a_source_is_read_as_pi_reads_it() {
        for (text, expected) in [
            ("npm:pi-btw", Source::Npm("pi-btw".into())),
            ("npm:pi-btw@0.11.1", Source::Npm("pi-btw".into())),
            ("npm:@acme/kit@^2", Source::Npm("@acme/kit".into())),
            ("git:github.com/ana/docs", git("github.com", "ana/docs")),
            ("git:github.com/ana/docs@v2", git("github.com", "ana/docs")),
            (
                "https://github.com/ana/docs.git",
                git("github.com", "ana/docs"),
            ),
            (
                "git:git@github.com:ana/docs@main",
                git("github.com", "ana/docs"),
            ),
            (
                "ssh://git@gitlab.com/ana/docs",
                git("gitlab.com", "ana/docs"),
            ),
            ("git:ana/docs", git("github.com", "ana/docs")),
            ("../mine", Source::Local("../mine".into())),
        ] {
            assert_eq!(Source::parse(text), expected, "{text}");
        }
    }

    #[test]
    fn each_kind_has_its_folder_name_and_identity() {
        let (base, home) = (Path::new("/h/agent"), Path::new("/h"));
        for (text, folder, name, identity) in [
            (
                "npm:@acme/kit@2",
                "/h/agent/npm/node_modules/@acme/kit",
                "@acme/kit",
                "npm:@acme/kit",
            ),
            (
                "git:github.com/ana/docs@v2",
                "/h/agent/git/github.com/ana/docs",
                "docs",
                "git:github.com/ana/docs",
            ),
            ("../mine/.", "/h/mine", "mine", "local:/h/mine"),
            ("~/kit", "/h/kit", "kit", "local:/h/kit"),
        ] {
            let source = Source::parse(text);
            assert_eq!(source.folder(base, home), Path::new(folder), "{text}");
            assert_eq!(source.name(), name, "{text}");
            #[cfg(unix)]
            assert_eq!(source.identity(base, home), identity, "{text}");
        }
    }
}
