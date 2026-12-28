//! The diagram out of the app: all of it as an image, and as Mermaid's text.

use std::path::PathBuf;

use gentle_core::db::graph::picture::{self as drawing, Words};

use super::render::more_said;
use super::*;
use crate::shared::canvas::picture;

/// The words of a picture are asked for before leaving the UI thread: for
/// each number of columns there may be more.
type More = HashMap<usize, String>;

impl DiagramView {
    fn told(&mut self, text: String, failed: bool, cx: &mut Context<Self>) {
        self.said = Some(Said { text, failed });
        cx.notify();
    }

    /// The tables drawn now.
    fn drawn(&self) -> Vec<usize> {
        let shown = self.shown().into_iter();
        shown.filter(|&table| !self.is_hidden(table)).collect()
    }

    pub(super) fn copy_mermaid(&mut self, cx: &mut Context<Self>) {
        let tables = self.drawn();
        let text = drawing::mermaid(&self.catalog, &tables);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        let (one, many) = (
            "database.diagram.tables.one",
            "database.diagram.tables.many",
        );
        let tables = count(cx, tables.len(), one, many);
        let said = say(cx, "database.diagram.mermaid.done", &[("tables", &tables)]);
        self.told(said, false, cx);
    }

    /// Ask where, and draw it there: whole, as it is laid out now, and as
    /// sharp as the limits of an image let.
    pub(super) fn save_image(&mut self, cx: &mut Context<Self>) {
        let Some(laid) = self.laid.clone().filter(|_| self.exporting.is_none()) else {
            return;
        };
        self.said = None;
        let (catalog, graph) = (self.catalog.clone(), self.graph.clone());
        let hidden: BTreeSet<usize> = match self.only {
            Some(_) => BTreeSet::new(),
            None => (0..graph.schemas.len())
                .filter(|&schema| self.state.hidden.contains(&graph.schemas[schema]))
                .collect(),
        };
        let more: More = laid
            .rows
            .iter()
            .map(|rows| (rows.more, more_said(rows.more, cx)))
            .collect();
        let guessed = language::text(cx, "database.diagram.guessed.whole");
        let palette = picture::palette();
        let name = language::text(cx, "database.diagram.image.name");
        let folder = dirs::download_dir().or_else(dirs::home_dir);
        let picked =
            cx.prompt_for_new_path(&folder.unwrap_or_default(), Some(&format!("{name}.png")));
        self.exporting = Some(cx.spawn(async move |this, cx| {
            let to = match picked.await {
                Ok(Ok(Some(path))) => Ok(path),
                Ok(Err(error)) => Err(error.to_string()),
                // Cancelled.
                _ => {
                    let _ = this.update(cx, |this, cx| {
                        this.exporting = None;
                        cx.notify();
                    });
                    return;
                }
            };
            let made = match to {
                Ok(path) => {
                    let draw = move || -> Result<(PathBuf, f32), String> {
                        let more = |n: usize| more.get(&n).cloned().unwrap_or_default();
                        let words = Words {
                            more: &more,
                            guessed,
                        };
                        let (svg, size) =
                            drawing::svg(&catalog, &graph, &laid, &hidden, &palette, &words);
                        let scale = drawing::scale_for(size);
                        let png = picture::png(&svg, size, scale)?;
                        std::fs::write(&path, png).map_err(|e| e.to_string())?;
                        Ok((path, scale))
                    };
                    cx.background_spawn(async move { draw() }).await
                }
                Err(error) => Err(error),
            };
            let _ = this.update(cx, |this, cx| {
                this.exporting = None;
                match made {
                    Ok((path, scale)) => {
                        let path = path.display().to_string();
                        let percent = format!("{:.0}", scale * 100.);
                        let values = [("path", path.as_str()), ("n", percent.as_str())];
                        // Under its own size, it is said.
                        let key = match scale < 1. {
                            true => "database.diagram.image.small",
                            false => "database.diagram.image.done",
                        };
                        this.told(say(cx, key, &values), false, cx);
                    }
                    Err(error) => {
                        let values = [("why", error.as_str())];
                        this.told(say(cx, "database.diagram.image.failed", &values), true, cx);
                    }
                }
            });
        }));
        cx.notify();
    }
}
