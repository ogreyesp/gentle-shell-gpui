//! What the screen shows of an inventory, without drawing it: which rows, in
//! what order, how many of each kind, and how a figure is written.

use std::collections::HashMap;

use gentle_core::project_inventory::{Context, Inventory, Item, Kind, Origin, Part, State};

/// What the list is narrowed to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    All,
    Of(Kind),
    /// Those that look like another one.
    Twins,
}

impl Filter {
    pub const ALL: [Self; 6] = [
        Self::All,
        Self::Of(Kind::Skill),
        Self::Of(Kind::Mcp),
        Self::Of(Kind::Package),
        Self::Of(Kind::Instructions),
        Self::Twins,
    ];

    fn takes(self, item: &Item) -> bool {
        match self {
            Self::All => true,
            Self::Of(kind) => item.kind == kind,
            Self::Twins => item.twin.is_some(),
        }
    }

    /// How many of `items` it leaves, whatever is searched.
    pub fn count(self, items: &[Item]) -> usize {
        items.iter().filter(|item| self.takes(item)).count()
    }
}

/// The rows of `shown`: what takes the most in every conversation first, ties
/// by name. The order is `read`'s, as it is on disk, so a switch moved leaves
/// its row under the pointer.
pub fn rows<'a>(
    read: &Inventory,
    shown: &'a Inventory,
    filter: Filter,
    query: &str,
) -> Vec<&'a Item> {
    let always: HashMap<&str, usize> = read
        .items
        .iter()
        .map(|item| (item.id.as_str(), item.always))
        .collect();
    let query = query.trim().to_lowercase();
    let mut rows: Vec<_> = shown
        .items
        .iter()
        .filter(|item| filter.takes(item) && item.name.to_lowercase().contains(&query))
        .collect();
    let weight = |item: &Item| always.get(item.id.as_str()).copied().unwrap_or_default();
    rows.sort_by_cached_key(|item| (std::cmp::Reverse(weight(item)), item.name.to_lowercase()));
    rows
}

/// Whether what it takes was measured or read, and isn't just missing.
pub fn is_known(item: &Item, measured: bool) -> bool {
    let from_a_conversation = match item.kind {
        Kind::Mcp | Kind::Package => true,
        Kind::Instructions => item.origin == Origin::GentleShell,
        Kind::Skill => false,
    };
    measured || !from_a_conversation || item.always.max(item.would_take) > 0
}

pub fn total(parts: &[Part]) -> usize {
    parts.iter().map(|part| part.tokens).sum()
}

/// Whether the user has it on, loaded or not.
pub fn is_on(item: &Item) -> bool {
    item.state != State::Off
}

/// `context`, with each part changed as `shown` changes `read`.
pub fn adjusted(context: &Context, read: &Inventory, shown: &Inventory) -> Context {
    let of = |inventory: &Inventory, part: &Part| {
        let mut parts = inventory.parts.iter();
        parts
            .find(|own| own.kind == part.kind)
            .map_or(0, |own| own.tokens)
    };
    let moved =
        |tokens: usize, before: usize, after: usize| (tokens + after).saturating_sub(before);
    Context {
        used: moved(context.used, total(&read.parts), total(&shown.parts)),
        window: context.window,
        parts: context
            .parts
            .iter()
            .map(|part| Part {
                kind: part.kind,
                tokens: moved(part.tokens, of(read, part), of(shown, part)),
            })
            .collect(),
    }
}

/// `n` tokens in few digits: "365", "49,6 k", "1 M", with the language's
/// decimal `point`.
pub fn tokens(n: usize, point: &str) -> String {
    let (unit, name) = match n {
        0..1_000 => return n.to_string(),
        // From here on it would read "1000 k".
        1_000..999_950 => (1_000., "k"),
        _ => (1_000_000., "M"),
    };
    let figure = format!("{:.1}", n as f64 / unit);
    let figure = figure.strip_suffix(".0").unwrap_or(&figure);
    // A no-break space: the unit stays with its figure.
    format!("{}\u{a0}{name}", figure.replace('.', point))
}
