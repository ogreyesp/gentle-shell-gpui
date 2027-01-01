//! Mermaid diagrams in Markdown: the file preview and the conversation.
//! Each ` ```mermaid ` block is drawn as an SVG image by merman's CLI, the
//! *diagram renderer*: not part of the app, it is downloaded the first time
//! someone asks for it (see [`install`]). A block shows as its source until
//! it is drawn (off the UI thread), and stays source with the error under it
//! when it can't be.

use crate::shared::button::ActionButton;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{Read, Write as _};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, LazyLock, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use gentle_core::markdown::mermaid_blocks;
use gpui_kit::assets::IconName;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{Icon, Sizable as _, h_flex};
use gpui_kit::{
    App, BorrowAppContext as _, Div, ElementId, Global, Image, ImageFormat, ImageSource,
    IntoElement as _, ParentElement as _, SharedUri, Styled as _, Task, div,
};

use crate::features::setup::Words;
use crate::shared::{language, ui};

/// How a document's images name a drawn diagram: `mermaid:<key>`.
const SCHEME: &str = "mermaid:";
/// Drawn diagrams kept besides those a preview shows; a long typing session
/// makes many.
const KEEP: usize = 64;
/// The longest one diagram may take: its renderer is ended then. What says so
/// (`files.mermaid.too_slow`) names it.
const LIMIT: Duration = Duration::from_secs(20);
/// The most a renderer may write (bytes); a drawing is far under it.
const MOST: u64 = 32 << 20;

/// The diagram renderer, app-wide: previews and the Docs screen follow it.
#[derive(Clone, Debug, PartialEq)]
pub enum Renderer {
    Missing,
    Installing(String),
    Ready(PathBuf),
    Failed(String),
}

pub struct RendererState {
    renderer: Renderer,
    _install: Task<()>,
}

impl Global for RendererState {}

impl RendererState {
    /// What a diagram the renderer refused with `error` says.
    pub fn refusal(error: &str) -> String {
        format!("Mermaid couldn't draw this diagram: {error}")
    }

    /// The fonts a drawn diagram names, for who rasterizes it.
    pub fn fonts() -> Arc<fontdb::Database> {
        FONTS.clone()
    }
}

/// Stands for merman's CLI in tests, on any system: see [`draw`].
#[cfg(test)]
const TEST_CLI: &str = "test-renderer";

#[cfg(test)]
impl RendererState {
    /// Diagrams are drawn from now on: 400 × 200 px, 20000 × 400 when the
    /// source says `wide`, or refused when it says `broken`.
    pub fn use_for_test(cx: &mut App) {
        Self::set_for_test(Renderer::Ready(TEST_CLI.into()), cx);
    }

    pub fn set_for_test(renderer: Renderer, cx: &mut App) {
        cx.set_global(Self {
            renderer,
            _install: Task::ready(()),
        });
    }
}

pub(super) fn init(cx: &mut App) {
    let renderer =
        crate::features::setup::diagram_renderer().map_or(Renderer::Missing, Renderer::Ready);
    cx.set_global(RendererState {
        renderer,
        _install: Task::ready(()),
    });
}

/// The diagram renderer's state (`Missing` before [`init`], as in tests
/// that don't set the app up).
pub fn renderer(cx: &App) -> &Renderer {
    static MISSING: Renderer = Renderer::Missing;
    cx.try_global::<RendererState>()
        .map_or(&MISSING, |state| &state.renderer)
}

/// The diagram renderer to draw with, off the UI thread.
#[derive(Clone)]
pub struct Cli {
    path: PathBuf,
    /// What a diagram that takes longer than [`LIMIT`] says.
    too_slow: String,
}

/// The renderer at a path, for tests.
#[cfg(test)]
impl From<&str> for Cli {
    fn from(path: &str) -> Self {
        Self {
            path: path.into(),
            too_slow: "Too slow".into(),
        }
    }
}

/// The diagram renderer, once installed.
pub fn ready_cli(cx: &App) -> Option<Cli> {
    match renderer(cx) {
        Renderer::Ready(path) => Some(Cli {
            path: path.clone(),
            too_slow: language::text(cx, "files.mermaid.too_slow"),
        }),
        _ => None,
    }
}

/// The app's theme is dark: Mermaid draws in its dark theme.
pub fn dark(cx: &App) -> bool {
    cx.try_global::<crate::shared::themes::Themes>()
        .is_none_or(|themes| !themes.active_theme().light)
}

/// Where `blocks` Mermaid blocks show and no renderer draws them: what they
/// are and a way to draw them (a one-time download, not part of the app);
/// `None` once the renderer is there. `id` names the button.
pub fn banner(blocks: usize, id: impl Into<ElementId>, cx: &App) -> Option<Div> {
    let (line, action) = match renderer(cx) {
        _ if blocks == 0 => return None,
        Renderer::Ready(_) => return None,
        Renderer::Missing => (
            format!(
                "{blocks} Mermaid {} here. Draw {} with the diagram renderer, a one-time download of about 20 MB.",
                if blocks == 1 { "diagram" } else { "diagrams" },
                if blocks == 1 { "it" } else { "them" },
            ),
            Some("Install"),
        ),
        Renderer::Installing(progress) => (progress.clone(), None),
        Renderer::Failed(error) => (
            format!("The diagram renderer couldn't be installed: {error}"),
            Some("Try again"),
        ),
    };
    let installing = matches!(renderer(cx), Renderer::Installing(_));
    Some(
        h_flex()
            .px_3()
            .py_2()
            .gap_2()
            .rounded_lg()
            .bg(ui::surface())
            .text_xs()
            .text_color(ui::muted())
            .child(if installing {
                Spinner::new()
                    .xsmall()
                    .color(ui::accent_icon())
                    .into_any_element()
            } else {
                Icon::new(IconName::Workflow)
                    .xsmall()
                    .text_color(ui::info())
                    .into_any_element()
            })
            .child(div().flex_1().min_w_0().child(line))
            .children(action.map(|label| {
                ActionButton::new(id)
                    .primary()
                    .xsmall()
                    .label(label)
                    .on_click(|_, _, cx| install(cx))
            })),
    )
}

/// Download and install the diagram renderer; observers of the global (the
/// previews, the Docs screen) redraw as it goes.
pub fn install(cx: &mut App) {
    if matches!(renderer(cx), Renderer::Installing(_) | Renderer::Ready(_)) {
        return;
    }
    let set = |renderer: Renderer, cx: &mut App| {
        cx.update_global::<RendererState, _>(|state, _| state.renderer = renderer);
    };
    set(Renderer::Installing("Starting the download…".into()), cx);
    let words = Words::read(cx);
    let (tx, rx) = async_channel::unbounded::<String>();
    let task = cx.spawn(async move |cx| {
        let work = cx.background_executor().spawn(async move {
            crate::features::setup::install_diagram_renderer(
                &move |line| {
                    let _ = tx.try_send(line);
                },
                &words,
            )
        });
        while let Ok(line) = rx.recv().await {
            let line = line.trim().to_string();
            cx.update(|cx| set(Renderer::Installing(line), cx));
        }
        let done = work.await;
        cx.update(|cx| {
            set(
                match done {
                    Ok(path) => Renderer::Ready(path),
                    Err(error) => Renderer::Failed(error),
                },
                cx,
            )
        });
    });
    cx.global_mut::<RendererState>()._install = task;
}

#[derive(Clone)]
enum Drawing {
    Pending,
    Ready(Arc<Image>),
    Failed(String),
}

/// The diagrams of one text (a preview), or of all of a conversation's, by
/// source and theme.
#[derive(Default)]
pub struct Diagrams {
    drawn: Mutex<HashMap<u64, Drawing>>,
    /// Of many texts, prepared one by one: none is dropped, since any may be
    /// in one of the others.
    many: bool,
}

/// A diagram to draw: its key, its source, the theme and the renderer.
pub struct Job {
    key: u64,
    source: String,
    dark: bool,
    cli: Cli,
}

impl Job {
    /// One drawn on its own, kept by who asks for it.
    pub fn new(source: &str, dark: bool, cli: Cli) -> Self {
        Self {
            key: key(source, dark),
            source: source.to_string(),
            dark,
            cli,
        }
    }
}

/// What [`Diagrams::prepare`] gives the preview.
pub struct Prepared {
    /// The document as shown.
    pub text: String,
    /// Mermaid blocks in it.
    pub blocks: usize,
    /// Diagrams still to draw (only with a renderer).
    pub jobs: Vec<Job>,
}

impl Diagrams {
    /// Those of one conversation: another one gets its own.
    pub fn of_a_conversation() -> Self {
        Self {
            many: true,
            ..Self::default()
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Drawing>> {
        self.drawn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `text` as the preview shows it: drawn diagrams as images, the others
    /// as their source (with the error under a failed one). Without a
    /// renderer (`cli`) nothing is drawn.
    pub fn prepare(&self, text: &str, dark: bool, cli: Option<&Cli>) -> Prepared {
        let blocks = mermaid_blocks(text);
        let mut prepared = Prepared {
            text: String::with_capacity(text.len()),
            blocks: blocks.len(),
            jobs: Vec::new(),
        };
        let Some(cli) = cli else {
            prepared.text.push_str(text);
            return prepared;
        };
        let mut cache = self.lock();
        let mut shown = HashSet::new();
        let mut at = 0;
        for block in blocks {
            let source = &text[block.source.clone()];
            let key = key(source, dark);
            shown.insert(key);
            let out = &mut prepared.text;
            out.push_str(&text[at..block.range.start]);
            match cache.get(&key) {
                Some(Drawing::Ready(_)) => {
                    out.push_str(&format!("![Mermaid diagram]({SCHEME}{key})\n"));
                }
                Some(Drawing::Failed(error)) => {
                    out.push_str(&text[block.range.clone()]);
                    out.push_str(&format!("\n> {}\n", RendererState::refusal(error)));
                }
                Some(Drawing::Pending) => out.push_str(&text[block.range.clone()]),
                None => {
                    out.push_str(&text[block.range.clone()]);
                    cache.insert(key, Drawing::Pending);
                    prepared.jobs.push(Job::new(source, dark, cli.clone()));
                }
            }
            at = block.range.end;
        }
        prepared.text.push_str(&text[at..]);
        if !self.many && cache.len() > KEEP {
            // Edits leave old versions behind; keep what the text shows.
            cache.retain(|key, d| shown.contains(key) || matches!(d, Drawing::Pending));
        }
        prepared
    }

    /// Store what drawing `job` gave.
    pub fn finish(&self, job: &Job, drawn: Result<Vec<u8>, String>) {
        let drawing = match drawn {
            Ok(svg) => Drawing::Ready(Arc::new(Image::from_bytes(ImageFormat::Svg, svg))),
            Err(error) => Drawing::Failed(error),
        };
        self.lock().insert(job.key, drawing);
    }

    /// Whether the diagram of `source` is drawn.
    pub fn is_drawn(&self, source: &str, dark: bool) -> bool {
        matches!(self.lock().get(&key(source, dark)), Some(Drawing::Ready(_)))
    }

    /// The image for a `mermaid:<key>` URI, if it is one.
    pub fn image(&self, uri: &SharedUri) -> Option<ImageSource> {
        let key: u64 = uri.strip_prefix(SCHEME)?.parse().ok()?;
        match self.lock().get(&key)? {
            Drawing::Ready(image) => Some(ImageSource::Image(image.clone())),
            _ => None,
        }
    }
}

fn key(source: &str, dark: bool) -> u64 {
    let mut hasher = DefaultHasher::new();
    source.hash(&mut hasher);
    dark.hash(&mut hasher);
    hasher.finish()
}

/// The system's fonts, loaded once (it takes a moment).
static FONTS: LazyLock<Arc<fontdb::Database>> = LazyLock::new(|| {
    let mut db = fontdb::Database::new();
    db.load_system_fonts();
    Arc::new(db)
});

/// The sans font the renderer measures text with: the one GPUI's SVG
/// renderer will draw it with, so labels fit their boxes.
static FONT: LazyLock<Option<(String, PathBuf)>> = LazyLock::new(|| {
    let db = &FONTS;
    let families = [
        "Arial",
        "Helvetica",
        "Segoe UI",
        "DejaVu Sans",
        "Liberation Sans",
    ]
    .map(fontdb::Family::Name);
    let face = families
        .iter()
        .chain([&fontdb::Family::SansSerif])
        .find_map(|family| {
            let id = db.query(&fontdb::Query {
                families: std::slice::from_ref(family),
                ..fontdb::Query::default()
            })?;
            let face = db.face(id)?;
            let path = match &face.source {
                fontdb::Source::File(path) => path.clone(),
                fontdb::Source::SharedFile(path, _) => path.clone(),
                fontdb::Source::Binary(_) => return None,
            };
            Some((face.families.first()?.0.clone(), path))
        })?;
    Some(face)
});

/// `source` with the app's `init` directive. Mermaid only reads a front
/// matter (a title, a config) that comes first, so it goes after one. It ends
/// where a `---` is as far in as the one that opens it: another one may be
/// part of a value.
fn with_init(source: &str, init: &str) -> String {
    let directive = format!("%%{{init: {{{init}}}}}%%");
    let lines = source.split_inclusive('\n');
    // The blank lines before it, which the renderer doesn't take.
    let blank = |line: &&str| line.trim().is_empty();
    let start: usize = lines.clone().take_while(blank).map(str::len).sum();
    let mut end = start;
    let mut opening = None;
    for line in lines.skip_while(blank) {
        end += line.len();
        let line = line.trim_end();
        match opening {
            None if line.trim_start() == "---" => opening = Some(line),
            None => break,
            Some(opening) if line == opening => {
                return format!("{}{directive}\n{}", &source[start..end], &source[end..]);
            }
            Some(_) => {}
        }
    }
    format!("{directive}\n{source}")
}

/// Draw `job` as SVG with the renderer. Tens of milliseconds, [`LIMIT`] at
/// most: call it off the UI thread.
pub fn draw(job: &Job) -> Result<Vec<u8>, String> {
    draw_within(job, LIMIT)
}

fn draw_within(job: &Job, limit: Duration) -> Result<Vec<u8>, String> {
    #[cfg(test)]
    if job.cli.path.as_os_str() == TEST_CLI {
        let fill = if job.dark { "#112233" } else { "#ddeeff" };
        let (w, h) = match job.source.contains("wide") {
            true => (20000, 400),
            false => (400, 200),
        };
        return match job.source.contains("broken") {
            true => Err("line 1: broken".into()),
            false => Ok(format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}"><rect width="{w}" height="{h}" fill="{fill}"/></svg>"#
            )
            .into_bytes()),
        };
    }
    let mut init = vec![format!(
        "\"theme\": \"{}\"",
        if job.dark { "dark" } else { "default" }
    )];
    let mut command = pi_rpc::command(&job.cli.path);
    // Of its own, for `kill_tree`.
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    command.args([
        "render",
        "-",
        "-o",
        "-",
        "-f",
        "svg",
        "--svg-pipeline",
        "resvg-safe",
        "-q",
    ]);
    if let Some((family, path)) = FONT.as_ref() {
        command.arg("--font-file").arg(path);
        init.push(format!("\"fontFamily\": \"{family}\""));
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("couldn't start the diagram renderer: {e}"))?;
    let source = with_init(&job.source, &init.join(", "));
    let deadline = Instant::now() + limit;
    // One that hangs reads nothing, and holds its pipes: each on its thread.
    if let Some(mut stdin) = child.stdin.take() {
        // One that ends before it read it all says why itself.
        std::thread::spawn(move || stdin.write_all(source.as_bytes()));
    }
    let (out, err) = (read(child.stdout.take()), read(child.stderr.take()));
    let mut ended = || {
        let left = || deadline.saturating_duration_since(Instant::now());
        let out = out.recv_timeout(left()).ok()?;
        if out.len() as u64 > MOST {
            return Some(None);
        }
        let err = err.recv_timeout(left()).ok()?;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return Some(Some((status, out, err))),
                Ok(None) if !left().is_zero() => std::thread::sleep(Duration::from_millis(2)),
                _ => return None,
            }
        }
    };
    let none = "the diagram renderer gave no drawing";
    let (status, out, err) = match ended() {
        Some(Some(ended)) => ended,
        stopped => {
            pi_rpc::kill_tree(&mut child);
            return Err(match stopped {
                Some(_) => none.to_string(),
                None => job.cli.too_slow.clone(),
            });
        }
    };
    if status.success() && !out.is_empty() {
        Ok(out)
    } else {
        let error = String::from_utf8_lossy(&err).trim().to_string();
        Err(if error.is_empty() || err.len() as u64 > MOST {
            none.to_string()
        } else {
            error
        })
    }
}

/// All that comes out of `pipe`, once it is closed or gave over [`MOST`].
fn read(pipe: Option<impl Read + Send + 'static>) -> mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(pipe) = pipe {
            let _ = pipe.take(MOST + 1).read_to_end(&mut bytes);
        }
        let _ = tx.send(bytes);
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::{Cli, Diagrams, KEEP, draw, with_init};

    fn cli(path: &str) -> Cli {
        Cli {
            path: path.into(),
            too_slow: "too slow".into(),
        }
    }

    const DOC: &str = "# Flow\n\n```mermaid\nflowchart LR\n  a[Start] --> b[End]\n```\n\nafter\n";

    #[test]
    fn without_a_renderer_diagrams_stay_source_and_nothing_is_drawn() {
        let prepared = Diagrams::default().prepare(DOC, true, None);
        assert_eq!(prepared.text, DOC);
        assert_eq!(prepared.blocks, 1);
        assert!(prepared.jobs.is_empty());
    }

    #[test]
    fn a_diagram_shows_as_source_until_drawn_then_as_an_image() {
        let diagrams = Diagrams::default();
        let cli = cli("merman-cli");
        let prepared = diagrams.prepare(DOC, true, Some(&cli));
        assert_eq!(prepared.text, DOC);
        assert_eq!(prepared.jobs.len(), 1);
        // Asked again while drawing: still the source, no second job.
        assert!(diagrams.prepare(DOC, true, Some(&cli)).jobs.is_empty());

        let svg = b"<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 10 10'/>".to_vec();
        diagrams.finish(&prepared.jobs[0], Ok(svg));
        let shown = diagrams.prepare(DOC, true, Some(&cli)).text;
        assert!(shown.starts_with("# Flow\n\n![Mermaid diagram](mermaid:"));
        assert!(shown.ends_with(")\n\nafter\n"));
        let uri = shown.split('(').nth(1).unwrap().split(')').next().unwrap();
        assert!(diagrams.image(&uri.to_string().into()).is_some());
        // The other theme is another drawing.
        assert_eq!(diagrams.prepare(DOC, false, Some(&cli)).jobs.len(), 1);
    }

    /// A text with diagram `n`, and what drawing one gives.
    fn doc(n: usize) -> String {
        format!("```mermaid\nflowchart LR\n  a --> b{n}\n```\n")
    }

    fn draw_all(diagrams: &Diagrams, text: &str) -> usize {
        let jobs = diagrams.prepare(text, true, Some(&cli("merman-cli"))).jobs;
        for job in &jobs {
            diagrams.finish(job, Ok(b"<svg/>".to_vec()));
        }
        jobs.len()
    }

    #[test]
    fn many_diagrams_in_a_text_are_drawn_once() {
        let diagrams = Diagrams::default();
        let text: String = (0..KEEP + 6).map(doc).collect();
        let drawn: Vec<usize> = (0..4).map(|_| draw_all(&diagrams, &text)).collect();
        assert_eq!(drawn, [KEEP + 6, 0, 0, 0]);
    }

    #[test]
    fn many_diagrams_of_a_conversation_are_drawn_once_and_stay() {
        let diagrams = Diagrams::of_a_conversation();
        let round = || -> usize { (0..KEEP + 6).map(|n| draw_all(&diagrams, &doc(n))).sum() };
        assert_eq!([round(), round(), round()], [KEEP + 6, 0, 0]);
        // Of the first answer too, long out of sight.
        let first = diagrams.prepare(&doc(0), true, Some(&cli("merman-cli")));
        let uri = first.text.split('(').nth(1).unwrap();
        let uri = uri.split(')').next().unwrap().to_string();
        assert!(diagrams.image(&uri.into()).is_some());
    }

    #[test]
    fn an_edited_text_leaves_its_old_diagrams_behind() {
        let diagrams = Diagrams::default();
        for n in 0..KEEP * 3 {
            assert_eq!(draw_all(&diagrams, &doc(n)), 1);
        }
        assert!(diagrams.lock().len() <= KEEP + 1);
    }

    #[test]
    fn the_apps_directive_goes_after_a_front_matter() {
        let init = "%%{init: {\"theme\": \"dark\"}}%%\n";
        let with = |source: &str| with_init(source, "\"theme\": \"dark\"");
        let plain = "flowchart LR\n  a --> b";
        assert_eq!(with(plain), format!("{init}{plain}"));
        for front in [
            "---\ntitle: Buy\n---\n",
            "\n---  \r\ntitle: Buy\r\n--- \r\n",
        ] {
            assert_eq!(
                with(&format!("{front}{plain}")),
                format!("{}{init}{plain}", front.trim_start())
            );
        }
        // In a list item every line keeps its indent.
        let front = "   ---\n   title: Buy\n   ---\n";
        assert_eq!(
            with(&format!("\n{front}   {plain}")),
            format!("{front}{init}   {plain}")
        );
        // A `---` further in is part of a value, not its end.
        for (indent, line_end) in [("", "\n"), ("", "  \r\n"), ("   ", "\n")] {
            let front: String = ["---", "title: |", "  ---", "  Checkout", "---"]
                .map(|line| format!("{indent}{line}{line_end}"))
                .concat();
            assert_eq!(
                with(&format!("{front}{indent}{plain}")),
                format!("{front}{init}{indent}{plain}")
            );
        }
        // One that never closes isn't a front matter.
        let open = "---\ntitle: Buy\n";
        assert_eq!(with(open), format!("{init}{open}"));
    }

    #[test]
    fn a_text_left_without_diagrams_lets_go_of_the_drawn_ones() {
        let left = |diagrams: Diagrams| {
            let text: String = (0..KEEP + 6).map(doc).collect();
            draw_all(&diagrams, &text);
            let cli = "merman-cli".into();
            // Still being drawn when its block goes.
            diagrams.prepare(&doc(KEEP + 6), true, Some(&cli));
            draw_all(&diagrams, &text);
            assert_eq!(
                diagrams.prepare("no more", true, Some(&cli)).text,
                "no more"
            );
            diagrams.lock().len()
        };
        assert_eq!(left(Diagrams::default()), 1, "a preview's");
        let all = KEEP + 7;
        assert_eq!(left(Diagrams::of_a_conversation()), all, "a conversation's");
    }

    #[test]
    fn a_diagram_that_cannot_be_drawn_keeps_its_source_and_says_why() {
        let doc = "```mermaid\nnot a diagram at all\n```\n";
        let diagrams = Diagrams::default();
        let cli = cli("/nonexistent/merman-cli");
        let prepared = diagrams.prepare(doc, false, Some(&cli));
        let drawn = draw(&prepared.jobs[0]);
        assert!(drawn.is_err());
        diagrams.finish(&prepared.jobs[0], drawn);
        let shown = diagrams.prepare(doc, false, Some(&cli)).text;
        assert!(shown.starts_with(doc));
        assert!(shown.contains("> Mermaid couldn't draw this diagram:"));
    }

    /// `script` as the renderer of a source of `len` bytes, which gets
    /// `limit`.
    #[cfg(unix)]
    fn drawn_by(script: &str, len: usize, limit: std::time::Duration) -> Result<Vec<u8>, String> {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = crate::TestDir::new();
        let path = dir.0.join("renderer");
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        let job = super::Job::new(&"a".repeat(len), false, cli(path.to_str().unwrap()));
        super::draw_within(&job, limit)
    }

    /// One that never ends is ended, with what it started, whatever it left
    /// unread or open.
    #[cfg(unix)]
    #[test]
    fn a_renderer_that_hangs_is_ended_and_says_so() {
        use std::time::{Duration, Instant};
        let dir = crate::TestDir::new();
        let pid = dir.0.join("pid");
        for close in ["", "exec >&- 2>&-; "] {
            let script = format!(
                "sleep 6 & echo $! > '{}'; {close}wait; echo '<svg/>'",
                pid.display()
            );
            let started = Instant::now();
            let drawn = drawn_by(&script, 1 << 20, Duration::from_millis(1500));
            assert_eq!(drawn, Err("too slow".into()), "{close}");
            assert!(started.elapsed() < Duration::from_secs(5), "{close}");
            let pid = std::fs::read_to_string(&pid).unwrap();
            let runs = || {
                let mut kill = std::process::Command::new("kill");
                kill.args(["-0", pid.trim()])
                    .stderr(std::process::Stdio::null());
                kill.status().unwrap().success()
            };
            while runs() {
                let late = started.elapsed() > Duration::from_secs(5);
                assert!(!late, "what it started goes on");
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    /// One that writes without end fails, whatever it does after, without its
    /// time running out.
    #[cfg(unix)]
    #[test]
    fn a_renderer_that_writes_too_much_fails() {
        let limit = std::time::Duration::from_secs(30);
        for then in ["", "; sleep 60"] {
            let script = format!("head -c 40000000 /dev/zero{then}");
            let drawn = drawn_by(&script, 1, limit).map(|svg| svg.len());
            assert_eq!(drawn, Err("the diagram renderer gave no drawing".into()));
        }
    }

    /// Within its time it gives all it has, or its own error.
    #[cfg(unix)]
    #[test]
    fn what_a_renderer_says_is_kept_whole() {
        let limit = std::time::Duration::from_secs(30);
        let drawn = drawn_by("exec cat", 1 << 20, limit).unwrap();
        assert_eq!(drawn.iter().filter(|c| **c == b'a').count() >> 20, 1);
        for script in ["echo 'line 2: no' >&2; exit 1", "echo 'line 2: no' >&2"] {
            let drawn = drawn_by(script, 1 << 20, limit);
            assert_eq!(drawn, Err("line 2: no".into()));
        }
    }
}
