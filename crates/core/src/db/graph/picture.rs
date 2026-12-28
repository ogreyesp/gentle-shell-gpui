//! A diagram out of the app: whole as an SVG, which is what is drawn to save
//! an image, and as Mermaid's text.

use std::collections::BTreeSet;
use std::fmt::Write as _;

use super::layout::{COLUMN_ROW, HEADER, Layout, Line};
use super::{Graph, schema_tint};
use crate::db::model::Catalog;
use crate::genui::export::{Palette, fit, mermaid_ids, mermaid_word, svg_open, tint, xml};
use crate::genui::layout::{Point, Rect, orthogonal};

/// The longest side and the most pixels of an image: what other programs
/// open, without taking half of the memory.
pub const LONGEST: f32 = 16_000.;
pub const PIXELS: f32 = 60_000_000.;
/// Pixels per unit of one that fits.
const SHARP: f32 = 2.;
const MARGIN: f32 = 32.;

/// Pixels per unit for a picture of `size`: as sharp as the screen, or as
/// much as the limits let.
pub fn scale_for((w, h): (f32, f32)) -> f32 {
    let (w, h) = (w.max(1.), h.max(1.));
    SHARP.min(LONGEST / w.max(h)).min((PIXELS / (w * h)).sqrt())
}

/// What a picture says in the user's language.
pub struct Words<'a> {
    /// `n` columns more.
    pub more: &'a dyn Fn(usize) -> String,
    /// What a dashed line is.
    pub guessed: String,
}

/// The diagram as it is laid out, without the schemas of `hidden`, and its
/// size.
pub fn svg(
    catalog: &Catalog,
    graph: &Graph,
    layout: &Layout,
    hidden: &BTreeSet<usize>,
    palette: &Palette,
    words: &Words,
) -> (String, (f32, f32)) {
    let shown = |table: usize| !hidden.contains(&graph.schema[table]);
    let boxes = layout.boxes.iter().filter(|(s, _)| !hidden.contains(s));
    let lines = layout.lines.iter().filter(|line| {
        let r = &graph.relations[line.relation];
        shown(r.from) && shown(r.to)
    });
    let cards = layout.tables.iter().zip(&layout.rects).zip(&layout.rows);
    let cards = cards.filter(|((table, _), _)| shown(**table));
    let bounds = cards
        .clone()
        .map(|((_, rect), _)| *rect)
        .chain(boxes.clone().map(|(_, rect)| *rect))
        .chain(lines.clone().map(Line::bounds))
        .reduce(|a, b| a.union(&b))
        .unwrap_or_default()
        .inflate(MARGIN);
    let guesses = lines.clone().any(|l| graph.relations[l.relation].guessed);
    let foot = if guesses { 28. } else { 0. };
    let (w, h) = (bounds.w.ceil(), (bounds.h + foot).ceil());
    let mut out = String::new();
    svg_open(&mut out, w, h, palette);
    let _ = writeln!(
        out,
        r#"<g transform="translate({} {})">"#,
        -bounds.x, -bounds.y
    );
    for (schema, rect) in boxes {
        let color = tint(palette, schema_tint(*schema));
        frame(&mut out, rect, 16., color, 0.06, 0.4);
        let _ = writeln!(
            out,
            r#"<text x="{}" y="{}" font-size="{:.0}" font-weight="600" fill="{color}">{}</text>"#,
            rect.x + 14.,
            rect.y + layout.heading * 0.85,
            layout.heading / 2.,
            xml(&graph.schemas[*schema])
        );
    }
    for line in lines {
        relation(&mut out, graph, line, palette);
    }
    for ((&table, rect), rows) in cards {
        let info = &catalog.tables[table];
        let color = tint(palette, graph.tint(catalog, table));
        let _ = writeln!(
            out,
            r#"<rect x="{}" y="{}" width="{}" height="{}" rx="12" fill="{}"/>"#,
            rect.x, rect.y, rect.w, rect.h, palette.surface
        );
        frame(&mut out, rect, 12., color, 0.08, 0.6);
        let _ = writeln!(
            out,
            r#"<text x="{}" y="{}" font-size="13" font-weight="600" fill="{}">{}</text>"#,
            rect.x + 12.,
            rect.y + 24.,
            palette.text,
            xml(&fit(&info.id.name, 30))
        );
        let _ = writeln!(
            out,
            r#"<path d="M{} {}h{}" stroke="{color}" stroke-opacity="0.5"/>"#,
            rect.x,
            rect.y + HEADER,
            rect.w
        );
        let mut y = rect.y + HEADER + COLUMN_ROW / 2. + 4.;
        for &field in &rows.fields {
            let field = &info.fields[field];
            let key = info.primary.contains(&field.name);
            let points = info.foreign.iter().any(|f| f.columns.contains(&field.name));
            let (mark, tone) = match (key, points) {
                (true, _) => ("PK", palette.accent.as_str()),
                (_, true) => ("FK", palette.muted.as_str()),
                _ => ("", palette.muted.as_str()),
            };
            let nullable = if field.nullable { "?" } else { "" };
            let _ = writeln!(
                out,
                r#"<text x="{}" y="{y}" font-size="8" fill="{tone}">{mark}</text><text x="{}" y="{y}" font-size="12" fill="{}">{}</text><text x="{}" y="{y}" font-size="10" text-anchor="end" fill="{}">{}{nullable}</text>"#,
                rect.x + 10.,
                rect.x + 28.,
                palette.text,
                xml(&fit(&field.name, 21)),
                rect.right() - 10.,
                palette.muted,
                xml(&fit(&field.written, 14)),
            );
            y += COLUMN_ROW;
        }
        if rows.more > 0 {
            let _ = writeln!(
                out,
                r#"<text x="{}" y="{y}" font-size="11" fill="{}">{}</text>"#,
                rect.x + 28.,
                palette.muted,
                xml(&(words.more)(rows.more))
            );
        }
    }
    out.push_str("</g>\n");
    if guesses {
        let _ = writeln!(
            out,
            r#"<path d="M{MARGIN} {}h36" stroke="{}" stroke-width="1.5" stroke-dasharray="6 5"/><text x="{}" y="{}" font-size="12" fill="{}">{}</text>"#,
            h - 24.,
            palette.muted,
            MARGIN + 46.,
            h - 20.,
            palette.muted,
            xml(&words.guessed)
        );
    }
    out.push_str("</svg>\n");
    (out, (w, h))
}

fn frame(out: &mut String, rect: &Rect, radius: f32, color: &str, fill: f32, line: f32) {
    let _ = writeln!(
        out,
        r#"<rect x="{}" y="{}" width="{}" height="{}" rx="{radius}" fill="{color}" fill-opacity="{fill}" stroke="{color}" stroke-opacity="{line}"/>"#,
        rect.x, rect.y, rect.w, rect.h
    );
}

fn relation(out: &mut String, graph: &Graph, line: &Line, palette: &Palette) {
    let r = &graph.relations[line.relation];
    let path = orthogonal(&line.points);
    let mut d = String::new();
    let start = path.start();
    let _ = write!(d, "M{:.1} {:.1}", start.x, start.y);
    for s in &path.segments {
        let _ = write!(
            d,
            "C{:.1} {:.1} {:.1} {:.1} {:.1} {:.1}",
            s.c1.x, s.c1.y, s.c2.x, s.c2.y, s.to.x, s.to.y
        );
    }
    let dash = if r.guessed {
        r#" stroke-dasharray="6 5""#
    } else {
        ""
    };
    let _ = writeln!(
        out,
        r#"<path d="{d}" fill="none" stroke="{}" stroke-width="1.5"{dash}/>"#,
        palette.muted
    );
    let ends = [
        (path.start(), line.from_dir, r.many, true),
        (path.end(), line.to_dir, false, line.optional),
    ];
    for (p, dir, many, optional) in ends {
        let _ = writeln!(
            out,
            r#"<path d="{}" fill="none" stroke="{}" stroke-width="1.5"/>"#,
            foot(p, dir, many),
            palette.muted
        );
        if optional {
            let _ = writeln!(
                out,
                r#"<circle cx="{}" cy="{}" r="4" fill="{}" stroke="{}"/>"#,
                p.x + dir * 23.,
                p.y,
                palette.background,
                palette.muted
            );
        } else {
            let x = p.x + dir * 20.;
            let _ = writeln!(
                out,
                r#"<path d="M{x} {}v14" stroke="{}" stroke-width="1.5"/>"#,
                p.y - 7.,
                palette.muted
            );
        }
    }
}

/// Three prongs for many, a bar for one.
fn foot(p: Point, dir: f32, many: bool) -> String {
    if many {
        let apex = p.x + dir * 14.;
        let (x, up, down) = (p.x, p.y - 7., p.y + 7.);
        format!("M{x} {up}L{apex} {}L{x} {down}", p.y)
    } else {
        format!("M{} {}v14", p.x + dir * 8., p.y - 7.)
    }
}

/// `only` and the relations among them as a Mermaid `erDiagram`; a guess is
/// a dashed line, as in the diagram.
pub fn mermaid(catalog: &Catalog, only: &[usize]) -> String {
    let graph = Graph::new(catalog);
    let whole: Vec<String> = only
        .iter()
        .map(|&table| {
            let id = &catalog.tables[table].id;
            match graph.several_schemas() {
                true => format!("{}.{}", id.schema, id.name),
                false => id.name.clone(),
            }
        })
        .collect();
    let names = mermaid_ids("", whole.iter().map(String::as_str));
    let name = |table: usize| {
        let at = only.iter().position(|&own| own == table)?;
        Some(mermaid_word(&names[at], "table"))
    };
    let mut out = String::from("erDiagram\n");
    for (&table, own) in only.iter().zip(&names) {
        let info = &catalog.tables[table];
        let _ = writeln!(out, "  {} {{", mermaid_word(own, "table"));
        for field in &info.fields {
            let points = info.foreign.iter().any(|f| f.columns.contains(&field.name));
            let keys: Vec<&str> = [(info.primary.contains(&field.name), "PK"), (points, "FK")]
                .into_iter()
                .filter_map(|(on, key)| on.then_some(key))
                .collect();
            let _ = write!(
                out,
                "    {} {}",
                mermaid_word(&field.written, "any"),
                mermaid_word(&field.name, "column")
            );
            if !keys.is_empty() {
                let _ = write!(out, " {}", keys.join(", "));
            }
            out.push('\n');
        }
        out.push_str("  }\n");
    }
    for r in &graph.relations {
        let (Some(from), Some(to)) = (name(r.from), name(r.to)) else {
            continue;
        };
        let columns = |side: fn(&(String, String)) -> &String| {
            let names: Vec<&str> = r.columns.iter().map(|c| side(c).as_str()).collect();
            names.join(", ")
        };
        let _ = writeln!(
            out,
            "  {from} {}{}{} {to} : \"{} → {}\"",
            if r.many { "}o" } else { "|o" },
            if r.guessed { ".." } else { "--" },
            if r.optional { "o|" } else { "||" },
            columns(|c| &c.0).replace('"', "'"),
            columns(|c| &c.1).replace('"', "'"),
        );
    }
    out
}
