//! Stands for the diagram of tables: only its face, as the contract says it.

use std::sync::Arc;

use gentle_core::db::model::{Catalog, TableId};
use gpui_kit::*;
use serde::{Deserialize, Serialize};

/// Its folds and places, as they are kept.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DiagramState {
    pub table: Option<TableId>,
}

pub enum DiagramEvent {
    Open(TableId),
    Changed(DiagramState),
}

pub struct DiagramView {
    catalog: Arc<Catalog>,
    state: DiagramState,
}

impl EventEmitter<DiagramEvent> for DiagramView {}

impl DiagramView {
    pub fn new(catalog: Arc<Catalog>, saved: DiagramState, _: &mut Context<Self>) -> Self {
        Self {
            catalog,
            state: saved,
        }
    }

    pub fn show(&mut self, table: &TableId, cx: &mut Context<Self>) {
        self.state.table = Some(table.clone());
        cx.emit(DiagramEvent::Changed(self.state.clone()));
        cx.notify();
    }
}

impl Render for DiagramView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tables = self.catalog.tables.iter().enumerate();
        let one = |(at, table): (usize, &gentle_core::db::model::TableInfo)| {
            let id = table.id.clone();
            div()
                .id(("diagram-table", at))
                .role(Role::Button)
                .aria_label(id.name.clone())
                .child(id.name.clone())
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(DiagramEvent::Open(id.clone()));
                }))
        };
        div()
            .id("database-diagram")
            .debug_selector(|| "database-diagram".into())
            .size_full()
            .children(tables.map(one))
    }
}
