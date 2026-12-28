//! The Mermaid diagrams of the answers, taken away from them: a quiet row
//! under the answer for each one that is drawn, with the tools that keep it
//! in the project's library and open it in a pane or in a window of its own
//! (`genui/mermaid.rs`). Its picture stays in the answer.

use gentle_core::markdown::{MermaidBlock, mermaid_blocks, mermaid_keys};
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Sizable as _, h_flex};
use gpui_kit::*;

use crate::features::files;
use crate::features::genui::{self, DiagramEvent, MERMAID};
use crate::features::session::SessionView;
use crate::shared::ui;

use super::{has_mermaid, markdown_texts};

impl SessionView {
    /// The rows of the `blocks` of `text`, the block `at` of its item: what
    /// each drawn one is and its tools, or where it went.
    pub(super) fn diagram_rows(
        &self,
        text: &str,
        blocks: &[MermaidBlock],
        at: usize,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        // A helper's thread isn't in the conversation: one opened from there
        // couldn't be found again.
        if blocks.is_empty() || at == crate::features::session::agents::THREAD_BLOCK {
            return Vec::new();
        }
        let dark = files::mermaid_dark(cx);
        let keys = mermaid_keys(text, blocks);
        let rows = blocks.iter().zip(keys).enumerate();
        rows.filter_map(|(nth, (block, key))| {
            let source = &text[block.source.clone()];
            let id = format!("{MERMAID}{key}");
            let mut title = genui::mermaid_title(source, cx);
            if blocks.len() > 1 {
                title = format!("{}. {title}", nth + 1);
            }
            let row = match self.genui.render_away(&id, &title, cx) {
                Some(away) => away,
                None if !self.diagrams.is_drawn(source, dark) => return None,
                None => self.diagram_tools(nth, id, source, &title, cx),
            };
            Some(
                div()
                    .id(("answer-diagram", nth))
                    .debug_selector(move || format!("answer-diagram-{nth}"))
                    .role(Role::Group)
                    .aria_label(title)
                    .child(row)
                    .into_any_element(),
            )
        })
        .collect()
    }

    fn diagram_tools(
        &self,
        nth: usize,
        id: String,
        source: &str,
        title: &str,
        cx: &Context<Self>,
    ) -> AnyElement {
        let source: SharedString = source.to_string().into();
        let library = {
            let (id, source) = (id.clone(), source.clone());
            genui::library_tool(self.genui.kept.has(&id), cx).on_click(
                cx.listener(move |this, _, _, cx| this.keep_diagram(id.clone(), &source, cx)),
            )
        };
        let library = div()
            .debug_selector(move || format!("answer-diagram-{nth}-library"))
            .child(library);
        let tools = genui::diagram_places(cx).map(|(event, button)| {
            let (id, source) = (id.clone(), source.clone());
            let to = match event {
                DiagramEvent::Pane => "pane",
                _ => "window",
            };
            div()
                .debug_selector(move || format!("answer-diagram-{nth}-{to}"))
                .child(button.on_click(cx.listener(move |this, _, window, cx| {
                    this.open_diagram(&id, &source, &event, window, cx)
                })))
        });
        h_flex()
            .gap_1p5()
            .min_w_0()
            .text_size(rems(12. / 16.))
            .text_color(ui::muted())
            .child(Icon::new(IconName::Workflow).xsmall().flex_none())
            .child(div().min_w_0().truncate().child(title.to_string()))
            .child(
                h_flex()
                    .flex_none()
                    .gap_0p5()
                    .child(library)
                    .children(tools),
            )
            .into_any_element()
    }

    /// The source of the diagram `id`, while the part of the conversation
    /// that is loaded has it.
    pub(in crate::features::session) fn diagram_source(&self, id: &str) -> Option<String> {
        let wanted = id.strip_prefix(MERMAID)?;
        let texts = self.transcript.items.iter().flat_map(markdown_texts);
        texts
            .filter(|(_, text)| has_mermaid(text))
            .find_map(|(_, text)| {
                let blocks = mermaid_blocks(&text);
                let at = mermaid_keys(&text, &blocks)
                    .iter()
                    .position(|key| key == wanted)?;
                Some(text[blocks[at].source.clone()].to_string())
            })
    }

    /// Take the diagram `id` of an answer, drawn from `source`, where
    /// `place` says.
    fn open_diagram(
        &mut self,
        id: &str,
        source: &str,
        place: &DiagramEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let surface = self.genui.open_mermaid(id, source, cx);
        self.watch_surfaces(cx);
        match place {
            DiagramEvent::Pane => self.open_surface_pane(&surface, window, cx),
            _ => self.open_surface_window(id.to_string(), cx),
        }
    }
}
