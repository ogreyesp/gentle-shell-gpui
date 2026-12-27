//! The inventory as it would be with some switches moved.

use std::collections::HashMap;
use std::path::PathBuf;

use super::{Change, Inventory, Item, Kind, Part, PartKind, State};

/// `inventory` with `changes` made: what each thing takes, the skills of a
/// repeated name that come back or give way, and the parts. The order of its
/// skills is Pi's (the first of a name is the one loaded), so it has to be the
/// one it was read in.
pub fn with_changes(inventory: &Inventory, changes: &[Change]) -> Inventory {
    let mut after = inventory.clone();
    for change in changes {
        let Some(item) = after.items.iter_mut().find(|item| item.id == change.id) else {
            continue;
        };
        if item.fixed.is_some() || matches!(item.state, State::Failed(_)) {
            continue;
        }
        match (change.on, &item.state) {
            (false, _) => item.state = State::Off,
            (true, State::Off) => item.state = State::On,
            (true, _) => {}
        }
    }
    resolve(&mut after.items);
    for (kind, part) in [
        (Kind::Skill, PartKind::Skills),
        (Kind::Mcp, PartKind::Tools),
    ] {
        let takes = |items: &[Item]| -> usize {
            items
                .iter()
                .filter(|item| item.kind == kind)
                .map(|item| item.always)
                .sum()
        };
        let (before, now) = (takes(&inventory.items), takes(&after.items));
        if before == now {
            continue;
        }
        if !after.parts.iter().any(|known| known.kind == part) {
            after.parts.push(Part {
                kind: part,
                tokens: 0,
            });
        }
        for known in after.parts.iter_mut().filter(|known| known.kind == part) {
            known.tokens = if kind == Kind::Skill && now == 0 {
                // Without skills there are no words around the list either.
                0
            } else {
                known.tokens.saturating_sub(before) + now
            };
        }
    }
    after
}

/// Say which skill of each name is the one loaded, the first that is on, which
/// ones are loaded twice, and what everything that has a switch takes now.
pub fn resolve(items: &mut [Item]) {
    let mut loaded: HashMap<String, PathBuf> = HashMap::new();
    for item in items
        .iter_mut()
        .filter(|item| matches!(item.kind, Kind::Skill | Kind::Mcp))
    {
        if item.kind == Kind::Skill && matches!(item.state, State::On | State::Shadowed(_)) {
            let path = item.path.clone().unwrap_or_default();
            item.state = match loaded.get(&item.name) {
                Some(first) => State::Shadowed(first.clone()),
                None => {
                    loaded.insert(item.name.clone(), path);
                    State::On
                }
            };
        }
        item.always = match item.state {
            State::On | State::Connected => item.would_take,
            _ => 0,
        };
    }
    let names: Vec<(&str, bool)> = items
        .iter()
        .map(|item| {
            let loaded = item.kind == Kind::Skill && item.state == State::On;
            (item.name.as_str(), loaded)
        })
        .collect();
    let twins: Vec<Option<String>> = super::skills::twins(&names)
        .into_iter()
        .map(|twin| twin.map(|at| items[at].id.clone()))
        .collect();
    for (item, twin) in items.iter_mut().zip(twins) {
        item.twin = twin;
    }
}

#[cfg(test)]
mod tests {
    use super::super::reasons::Problem;
    use super::super::{Brings, Fixed, Item, Origin, Part};
    use super::*;
    use std::path::PathBuf;

    fn item(kind: Kind, id: &str, name: &str, would_take: usize, state: State) -> Item {
        Item {
            id: id.into(),
            kind,
            name: name.into(),
            origin: Origin::User,
            path: Some(PathBuf::from(format!("/{id}"))),
            settings: None,
            always: if matches!(state, State::On | State::Connected) {
                would_take
            } else {
                0
            },
            would_take,
            on_use: None,
            twin: None,
            state,
            fixed: None,
            brings: Brings::default(),
        }
    }

    fn sample() -> Inventory {
        let skill = |id: &str, name: &str, takes, state| item(Kind::Skill, id, name, takes, state);
        Inventory {
            folder: PathBuf::from("/w"),
            items: vec![
                skill("a1", "a", 10, State::On),
                skill("a2", "a", 20, State::Shadowed("/a1".into())),
                skill("a3", "a", 30, State::Shadowed("/a1".into())),
                skill("b", "b", 40, State::Off),
                skill("bad", "bad", 0, State::Failed(Problem::NoDescription)),
                item(Kind::Mcp, "docs", "docs", 500, State::Connected),
                item(Kind::Mcp, "wiki", "wiki", 0, State::Off),
            ],
            parts: vec![
                Part {
                    kind: PartKind::Tools,
                    tokens: 900,
                },
                Part {
                    kind: PartKind::GentleShell,
                    tokens: 70,
                },
                Part {
                    kind: PartKind::Skills,
                    tokens: 110,
                },
            ],
            measured: true,
        }
    }

    fn change(id: &str, on: bool) -> Change {
        Change { id: id.into(), on }
    }

    fn states(inventory: &Inventory) -> Vec<(&str, State, usize)> {
        inventory
            .items
            .iter()
            .map(|item| (item.id.as_str(), item.state.clone(), item.always))
            .collect()
    }

    fn part(inventory: &Inventory, kind: PartKind) -> usize {
        inventory
            .parts
            .iter()
            .find(|part| part.kind == kind)
            .map_or(0, |part| part.tokens)
    }

    #[test]
    fn a_copy_turned_off_isnt_repeated_any_more() {
        let own = item(Kind::Skill, "own", "pr", 10, State::On);
        let shells = item(Kind::Skill, "shells", "gentle-ai-pr", 10, State::On);
        let mut read = Inventory {
            items: vec![own, shells],
            ..Default::default()
        };
        resolve(&mut read.items);
        let twins = |inventory: &Inventory| -> Vec<Option<String>> {
            let items = inventory.items.iter();
            items.map(|item| item.twin.clone()).collect()
        };
        let both = [Some("shells".to_string()), Some("own".to_string())];
        assert_eq!(twins(&read), both);
        let off = with_changes(&read, &[change("own", false)]);
        assert_eq!(twins(&off), [None, None]);
        assert_eq!(twins(&with_changes(&off, &[change("own", true)])), both);
    }

    #[test]
    fn nothing_moved_changes_nothing() {
        assert_eq!(with_changes(&sample(), &[]), sample());
        // Nor does asking for what already is.
        assert_eq!(
            with_changes(&sample(), &[change("docs", true), change("b", false)]),
            sample()
        );
    }

    #[test]
    fn the_next_of_a_name_comes_back_when_the_first_goes() {
        let after = with_changes(&sample(), &[change("a1", false)]);
        assert_eq!(
            states(&after)[..3],
            [
                ("a1", State::Off, 0),
                ("a2", State::On, 20),
                ("a3", State::Shadowed("/a2".into()), 0),
            ]
        );
        assert_eq!(part(&after, PartKind::Skills), 120);
        assert_eq!(part(&after, PartKind::Tools), 900);
        // Off with all of its name: none is left.
        let after = with_changes(
            &sample(),
            &[
                change("a1", false),
                change("a2", false),
                change("a3", false),
            ],
        );
        assert_eq!(part(&after, PartKind::Skills), 0, "no list without skills");
    }

    #[test]
    fn a_skill_turned_on_takes_its_place_by_order() {
        let first = with_changes(&sample(), &[change("a1", false)]);
        assert_eq!(with_changes(&first, &[change("a1", true)]), sample());
        let after = with_changes(&sample(), &[change("b", true)]);
        assert_eq!(states(&after)[3], ("b", State::On, 40));
        assert_eq!(part(&after, PartKind::Skills), 150);
    }

    #[test]
    fn a_server_turned_off_frees_its_tools() {
        let after = with_changes(&sample(), &[change("docs", false), change("wiki", true)]);
        assert_eq!(states(&after)[5], ("docs", State::Off, 0));
        assert_eq!(states(&after)[6], ("wiki", State::On, 0));
        assert_eq!(after.items[5].would_take, 500);
        assert_eq!(part(&after, PartKind::Tools), 400);
        assert_eq!(part(&after, PartKind::GentleShell), 70);
    }

    #[test]
    fn what_has_no_switch_doesnt_move() {
        let mut inventory = sample();
        inventory.items[0].fixed = Some(Fixed::BuiltIn);
        let after = with_changes(
            &inventory,
            &[
                change("a1", false),
                change("bad", true),
                change("gone", true),
            ],
        );
        assert_eq!(after, inventory);
    }
}
