//! A [`Query`] as SQL. What a person writes is always bound, never pasted;
//! the names of columns are quoted.

use super::{
    Filter, Query, Sort,
    kinds::{Day, How, Order, is_day},
};
use std::fmt;

/// A column of the table the engine holds: its name there and how its text
/// is read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    pub name: String,
    pub how: How,
}

/// A value apart from its SQL.
#[derive(Clone, Debug, PartialEq)]
pub enum Bound {
    Text(String),
    Number(f64),
}

/// What the rows have to meet, and the values of its `?`, in order.
#[derive(Clone, Debug, PartialEq)]
pub struct Condition {
    pub sql: String,
    pub bound: Vec<Bound>,
}

/// What a query asks that the table can't answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wrong {
    Column(usize),
    /// That column has no numbers, or no days.
    Kind(usize),
    Day(String),
}

impl fmt::Display for Wrong {
    fn fmt(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Column(at) => write!(to, "the table has no column {}", at + 1),
            Self::Kind(at) => write!(to, "column {} isn't of that kind", at + 1),
            Self::Day(day) => write!(to, "{day} is no day"),
        }
    }
}

/// With more columns than these a search looks at one text of them all, with
/// something nobody writes between them: slower for a few, but looking at each
/// of a thousand takes the memory of a thousand.
const WIDE: usize = 100;

pub fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// How a text is compared: without its accents nor its capitals.
fn plain(sql: &str) -> String {
    format!("strip_accents(lower({sql}))")
}

impl Held {
    /// Its number or its moment; nothing for a text.
    pub fn value(&self) -> String {
        let name = quote(&self.name);
        match self.how {
            How::Text | How::List => "NULL".into(),
            How::Number(decimals) => {
                let (mark, group) = if decimals.comma {
                    (',', '.')
                } else {
                    ('.', ',')
                };
                let mut sql = name;
                if decimals.grouped {
                    sql = format!("replace({sql}, '{group}', '')");
                }
                if mark == ',' {
                    sql = format!("replace({sql}, ',', '.')");
                }
                format!("TRY_CAST({sql} AS DOUBLE)")
            }
            How::Date(day) => moment(&name, day),
        }
    }
}

fn moment(name: &str, day: Day) -> String {
    let mut sql = format!("trim({name})");
    let halves = day.times & (Day::HALVES | Day::HALVES_SECONDS) != 0;
    if day.order == Order::YearFirst && day.separator == '-' && day.padded && !halves {
        if day.zoned {
            // The zone goes away, and only after a time: `-02` ends a day too.
            sql = format!(r"regexp_replace({sql}, '^(.{{10}}[ T][0-9:.]+)(Z|[+-][0-9:]+)$', '\1')");
        }
        return format!("TRY_CAST({sql} AS TIMESTAMP)");
    }
    let mark = day.separator;
    let written = match day.order {
        Order::YearFirst => format!("%Y{mark}%m{mark}%d"),
        Order::DayFirst => format!("%d{mark}%m{mark}%Y"),
        Order::MonthFirst => format!("%m{mark}%d{mark}%Y"),
        Order::DayFirstShort => format!("%d{mark}%m{mark}%y"),
        Order::MonthFirstShort => format!("%m{mark}%d{mark}%y"),
    };
    let ways: Vec<String> = [
        (Day::ALONE, ""),
        (Day::MINUTES, " %H:%M"),
        (Day::SECONDS, " %H:%M:%S"),
        (Day::FRACTION, " %H:%M:%S.%f"),
        (Day::HALVES, " %I:%M %p"),
        (Day::HALVES_SECONDS, " %I:%M:%S %p"),
    ]
    .iter()
    .filter(|(time, _)| day.times & time != 0)
    .map(|(_, time)| format!("'{written}{time}'"))
    .collect();
    format!("try_strptime({sql}, [{}])", ways.join(", "))
}

fn contains(held: &Held) -> String {
    format!("contains({}, {})", plain(&quote(&held.name)), plain("?"))
}

fn at(columns: &[Held], column: usize) -> Result<&Held, Wrong> {
    columns.get(column).ok_or(Wrong::Column(column))
}

/// The rows a query leaves; none when it leaves them all.
pub fn condition(query: &Query, columns: &[Held]) -> Result<Option<Condition>, Wrong> {
    let mut all = Vec::new();
    let mut bound = Vec::new();
    if !query.search.is_empty() && columns.len() > WIDE {
        let names: Vec<String> = columns.iter().map(|held| quote(&held.name)).collect();
        let row = plain(&format!("concat_ws(chr(1), {})", names.join(", ")));
        all.push(format!("contains({row}, {})", plain("?")));
        bound.push(Bound::Text(query.search.clone()));
    } else if !query.search.is_empty() && !columns.is_empty() {
        let any = columns.iter().map(|held| {
            bound.push(Bound::Text(query.search.clone()));
            contains(held)
        });
        all.push(any.collect::<Vec<_>>().join(" OR "));
    }
    for filter in &query.filters {
        match filter {
            Filter::Contains { column, text } => {
                let held = at(columns, *column)?;
                if !text.is_empty() {
                    all.push(contains(held));
                    bound.push(Bound::Text(text.clone()));
                }
            }
            Filter::Numbers { column, from, to } => {
                let held = at(columns, *column)?;
                if !matches!(held.how, How::Number(_)) {
                    return Err(Wrong::Kind(*column));
                }
                for (end, is) in [(from, ">="), (to, "<=")] {
                    if let Some(end) = end {
                        all.push(format!("{} {is} ?", held.value()));
                        bound.push(Bound::Number(*end));
                    }
                }
            }
            Filter::Dates { column, from, to } => {
                let held = at(columns, *column)?;
                if !matches!(held.how, How::Date(_)) {
                    return Err(Wrong::Kind(*column));
                }
                // To the end of that day.
                for (end, is) in [
                    (from, ">= CAST(? AS DATE)"),
                    (to, "< CAST(? AS DATE) + INTERVAL 1 DAY"),
                ] {
                    if let Some(end) = end {
                        all.push(format!("{} {is}", held.value()));
                        bound.push(Bound::Text(day(end)?));
                    }
                }
            }
            Filter::OneOf { column, values } => {
                let name = quote(&at(columns, *column)?.name);
                let written: Vec<_> = values.iter().flatten().collect();
                let mut any = Vec::new();
                if !written.is_empty() {
                    any.push(format!(
                        "{name} IN ({})",
                        vec!["?"; written.len()].join(", ")
                    ));
                    bound.extend(written.into_iter().cloned().map(Bound::Text));
                }
                if values.contains(&None) {
                    any.push(format!("{name} IS NULL"));
                }
                if any.is_empty() {
                    any.push("false".into());
                }
                all.push(any.join(" OR "));
            }
            Filter::Empty { column } => {
                all.push(format!("{} IS NULL", quote(&at(columns, *column)?.name)));
            }
        }
    }
    Ok((!all.is_empty()).then(|| Condition {
        sql: format!("({})", all.join(") AND (")),
        bound,
    }))
}

/// `YYYY-MM-DD`, of a day there is.
fn day(text: &str) -> Result<String, Wrong> {
    let part = |range| -> Option<u32> {
        let part: &str = text.get(range)?;
        part.bytes()
            .all(|byte| byte.is_ascii_digit())
            .then(|| part.parse().ok())?
    };
    let marks = text.len() == 10 && text.get(4..5) == Some("-") && text.get(7..8) == Some("-");
    match (part(0..4), part(5..7), part(8..10)) {
        (Some(year), Some(month), Some(day)) if marks && is_day(year, month, day) => {
            Ok(text.into())
        }
        _ => Err(Wrong::Day(text.into())),
    }
}

/// Its order, the empty ones last both ways and the ones alike as they come
/// in the file, by the column `place`.
pub fn order(sort: Option<Sort>, columns: &[Held], place: &str) -> Result<String, Wrong> {
    let place = quote(place);
    let Some(sort) = sort else {
        return Ok(place);
    };
    let held = at(columns, sort.column)?;
    let way = if sort.descending { "DESC" } else { "ASC" };
    let key = if held.how.is_text() {
        let name = quote(&held.name);
        format!("{} {way} NULLS LAST, {name}", plain(&name))
    } else {
        held.value()
    };
    Ok(format!("{key} {way} NULLS LAST, {place}"))
}

#[cfg(test)]
mod tests {
    use super::super::{
        Filter,
        kinds::{Day, Decimals, Order},
    };
    use super::*;

    fn columns() -> Vec<Held> {
        let held = |name: &str, how| Held {
            name: name.into(),
            how,
        };
        vec![
            held("a\"; DROP TABLE t; --", How::Text),
            held(
                "n",
                How::Number(Decimals {
                    comma: true,
                    grouped: true,
                }),
            ),
            held(
                "d",
                How::Date(Day {
                    order: Order::YearFirst,
                    separator: '-',
                    padded: true,
                    times: Day::ALONE,
                    zoned: false,
                }),
            ),
        ]
    }

    fn of(query: Query) -> Condition {
        condition(&query, &columns()).unwrap().unwrap()
    }

    #[test]
    fn what_is_written_is_bound_and_never_in_the_sql() {
        let evil = "x' OR 1=1; DROP TABLE t; --";
        let found = of(Query {
            search: evil.into(),
            filters: vec![
                Filter::Contains {
                    column: 0,
                    text: evil.into(),
                },
                Filter::OneOf {
                    column: 0,
                    values: vec![Some(evil.into()), None],
                },
            ],
            sort: None,
        });
        assert!(!found.sql.contains("1=1"), "{}", found.sql);
        assert_eq!(found.bound, vec![Bound::Text(evil.into()); 5]);
        assert_eq!(found.sql.matches('?').count(), 5);
        // The name stays inside its quotes.
        assert_eq!(quote("a\"b"), "\"a\"\"b\"");
        assert!(found.sql.contains("\"a\"\"; DROP TABLE t; --\""));
    }

    #[test]
    fn a_query_that_asks_nothing_has_no_condition() {
        let none = Query {
            filters: vec![
                Filter::Contains {
                    column: 0,
                    text: String::new(),
                },
                Filter::Numbers {
                    column: 1,
                    from: None,
                    to: None,
                },
                Filter::Dates {
                    column: 2,
                    from: None,
                    to: None,
                },
            ],
            ..Query::default()
        };
        assert_eq!(condition(&none, &columns()), Ok(None));
        // A list with nothing in it leaves nothing.
        let list = of(Query {
            filters: vec![Filter::OneOf {
                column: 0,
                values: vec![],
            }],
            ..Query::default()
        });
        assert!(list.sql.contains("false") && list.bound.is_empty());
    }

    #[test]
    fn what_the_table_cannot_answer_is_said() {
        let ask = |filter| {
            condition(
                &Query {
                    filters: vec![filter],
                    ..Query::default()
                },
                &columns(),
            )
        };
        assert_eq!(ask(Filter::Empty { column: 9 }), Err(Wrong::Column(9)));
        assert_eq!(
            ask(Filter::Numbers {
                column: 0,
                from: Some(1.),
                to: None
            }),
            Err(Wrong::Kind(0))
        );
        let day = |from: &str| {
            ask(Filter::Dates {
                column: 2,
                from: Some(from.into()),
                to: None,
            })
        };
        assert!(day("2026-02-28").is_ok());
        assert_eq!(day("2026-02-30"), Err(Wrong::Day("2026-02-30".into())));
        assert_eq!(day("yesterday"), Err(Wrong::Day("yesterday".into())));
        let sort = Some(Sort {
            column: 7,
            descending: false,
        });
        assert_eq!(order(sort, &columns(), "at"), Err(Wrong::Column(7)));
        assert!(!Wrong::Kind(0).to_string().is_empty());
    }

    #[test]
    fn the_order_ends_with_the_place_in_the_file() {
        assert_eq!(order(None, &columns(), "at").unwrap(), "\"at\"");
        let sorted = order(
            Some(Sort {
                column: 1,
                descending: true,
            }),
            &columns(),
            "at",
        )
        .unwrap();
        assert!(sorted.ends_with("DESC NULLS LAST, \"at\""), "{sorted}");
    }
}
