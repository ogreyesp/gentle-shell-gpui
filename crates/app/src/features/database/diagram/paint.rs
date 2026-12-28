//! What is on the canvas, painted in one go: the schemas' boxes, the
//! relations and the cards. They are no elements: with 300 tables in sight
//! there would be thousands, and moving the view has to follow the pointer.
//! For a screen reader the tables are the list of the search
//! (`diagram/render.rs`).
//!
//! The relations go along the axes, so their runs are rectangles, on whole
//! pixels: sharp, and much cheaper than strokes.

use std::collections::HashMap;

use gentle_core::db::graph::layout::{COLUMN_ROW, Line};
use gentle_core::db::graph::schema_tint;
use gentle_core::db::model::TableKind;
use gentle_core::genui::layout::CORNER;
use gpui_kit::assets::IconName;

use super::*;
use crate::shared::canvas::look;
use crate::shared::canvas::paint::grid;
use crate::shared::ui;

/// The marks at the ends of a relation show from this scale on.
const MARKS: f32 = 0.34;
/// The texts kept from one frame to the next: more than a big screen shows
/// from far, or each frame would shape them all again.
const KEPT: usize = 24_000;
/// A name seen from far, in px at 100 % of the interface: never smaller.
const FAR_TEXT: f32 = 9.;

/// The row of what isn't of a column.
const HEAD: usize = usize::MAX;

/// The texts already shaped at the size and in the colors of now.
#[derive(Default)]
pub(super) struct Texts {
    stamp: Option<Stamp>,
    known: HashMap<(usize, usize, Part, bool), Vec<ShapedLine>>,
}

#[derive(PartialEq)]
struct Stamp {
    laid: *const Layout,
    scale: u32,
    colors: [Hsla; 3],
    mono: SharedString,
}

/// Which text of a row, or of a header.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Part {
    Name,
    Schema,
    Type,
    Required,
    More,
    Far,
}

/// What one frame shows.
pub(super) struct Picture {
    pub catalog: Arc<Catalog>,
    pub graph: Arc<Graph>,
    pub laid: Arc<Layout>,
    /// By table.
    pub hidden: Vec<bool>,
    /// By table: whether folding it would leave something out.
    pub foldable: Arc<Vec<bool>>,
    pub lit: Option<Lit>,
    pub picked: Option<Pick>,
    pub hover: Option<Pick>,
    pub detailed: bool,
    pub scale: f32,
    /// The interface size.
    pub unit: f32,
    pub pan: Point<f32>,
    pub texts: Rc<RefCell<Texts>>,
    /// `n` columns more, for each number there is.
    pub more: HashMap<usize, SharedString>,
    pub required: SharedString,
}

impl Picture {
    fn at(&self, origin: Point<Pixels>, x: f32, y: f32) -> Point<Pixels> {
        point(
            origin.x + px(x * self.scale + self.pan.x),
            origin.y + px(y * self.scale + self.pan.y),
        )
    }

    fn on_screen(&self, origin: Point<Pixels>, rect: &Rect) -> Bounds<Pixels> {
        let s = self.scale;
        Bounds::new(
            self.at(origin, rect.x, rect.y),
            size(px(rect.w * s), px(rect.h * s)),
        )
    }

    fn drawn(&self, schema: usize) -> bool {
        let mut tables = self.laid.tables.iter();
        tables.any(|&table| self.graph.schema[table] == schema && !self.hidden[table])
    }

    pub fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let s = self.scale;
        let visible = Rect {
            x: -self.pan.x / s,
            y: -self.pan.y / s,
            w: f32::from(bounds.size.width) / s,
            h: f32::from(bounds.size.height) / s,
        };
        let stamp = Stamp {
            laid: Arc::as_ptr(&self.laid),
            scale: s.to_bits(),
            colors: [ui::fg(), ui::muted(), ui::faint()],
            mono: ui::mono(),
        };
        {
            let mut texts = self.texts.borrow_mut();
            if texts.stamp.as_ref() != Some(&stamp) || texts.known.len() > KEPT {
                texts.known.clear();
                texts.stamp = Some(stamp);
            }
        }
        let origin = bounds.origin;
        grid(bounds, s, self.pan, window);
        for (schema, rect) in &self.laid.boxes {
            if self.drawn(*schema) && rect.intersects(&visible) {
                self.area(origin, *schema, rect, window, cx);
            }
        }
        self.lines(origin, &visible, window);
        for (slot, rect) in self.laid.rects.iter().enumerate() {
            let table = self.laid.tables[slot];
            if !self.hidden[table] && rect.inflate(8.).intersects(&visible) {
                match self.detailed {
                    true => self.card(origin, slot, rect, &visible, window, cx),
                    false => self.far_card(origin, slot, rect, window, cx),
                }
            }
        }
    }

    // ── Relations ──────────────────────────────────────────────────────────

    fn lines(&self, origin: Point<Pixels>, visible: &Rect, window: &mut Window) {
        let seen = |line: &&Line| {
            let r = &self.graph.relations[line.relation];
            !self.hidden[r.from]
                && !self.hidden[r.to]
                && line.bounds().inflate(12.).intersects(visible)
        };
        let lit = |line: &Line| {
            let lit = self.lit.as_ref();
            lit.is_some_and(|lit| lit.relations.contains(&line.relation))
        };
        let soft = match self.lit {
            Some(_) => look::line().opacity(0.28),
            // From far they are many: the tables lead.
            None if self.scale < MARKS => look::line().opacity(0.6),
            None => look::line(),
        };
        let lines = self.laid.lines.iter().filter(seen);
        // Those that light up go over the rest.
        let (over, under): (Vec<&Line>, Vec<&Line>) = lines.partition(|line| lit(line));
        for (lines, color, width) in [
            (under, soft, look::EDGE_WIDTH),
            (over, ui::accent(), look::EDGE_WIDTH + 0.75),
        ] {
            // Several go by the same track: seen through, they would darken it.
            let pen = Pen::new(solid(color), width * self.scale.clamp(0.7, 1.5), window);
            // What isn't straight goes in one stroke.
            let mut strokes = PathBuilder::stroke(pen.width);
            let mut any = false;
            for line in &lines {
                any |= self.line(origin, line, &pen, visible, &mut strokes, window);
            }
            if self.scale >= MARKS {
                any |= self.marks(origin, &lines, &pen, &mut strokes, window);
            }
            if any && let Ok(strokes) = strokes.build() {
                window.paint_path(strokes, pen.color);
            }
        }
    }

    /// The runs of a relation, and its rounded corners in `strokes`: whether
    /// it had any.
    fn line(
        &self,
        origin: Point<Pixels>,
        line: &Line,
        pen: &Pen,
        visible: &Rect,
        strokes: &mut PathBuilder,
        window: &mut Window,
    ) -> bool {
        let points: Vec<Point<Pixels>> = line
            .points
            .iter()
            .map(|p| pen.on_grid(self.at(origin, p.x, p.y)))
            .collect();
        let guessed = self.graph.relations[line.relation].guessed;
        // Dashes no more than what is in sight needs.
        let edge = 40.;
        let sight = self.on_screen(origin, &visible.inflate(edge / self.scale));
        let corner = px(CORNER * self.scale);
        let mut from_corner = px(0.);
        let mut any = false;
        for (i, pair) in points.windows(2).enumerate() {
            let (a, b) = (pair[0], pair[1]);
            let to_corner = match points.get(i + 2) {
                Some(&c) => {
                    let radius = corner.min(length(a, b) / 2.).min(length(b, c) / 2.);
                    if radius < px(2.) { px(0.) } else { radius }
                }
                None => px(0.),
            };
            pen.run(a, b, from_corner, to_corner, guessed, &sight, window);
            if to_corner > px(0.) {
                pen.corner(a, b, points[i + 2], to_corner, strokes);
                any = true;
            }
            from_corner = to_corner;
        }
        any
    }

    /// Who has one and who has many: three prongs or a bar at each end, and
    /// then a ring where there may be none.
    fn marks(
        &self,
        origin: Point<Pixels>,
        lines: &[&Line],
        pen: &Pen,
        strokes: &mut PathBuilder,
        window: &mut Window,
    ) -> bool {
        let s = self.scale.clamp(0.4, 1.5);
        let mut any = false;
        let half = px(6. * s);
        for line in lines {
            let r = &self.graph.relations[line.relation];
            let (Some(first), Some(last)) = (line.points.first(), line.points.last()) else {
                continue;
            };
            let ends = [
                (first, line.from_dir, r.many, true),
                (last, line.to_dir, false, line.optional),
            ];
            for (p, dir, many, optional) in ends {
                let p = pen.on_grid(self.at(origin, p.x, p.y));
                let middle = p.y + pen.width / 2.;
                let bar = |far: f32, window: &mut Window| {
                    let x = p.x + px(dir * far * s);
                    let bounds = Bounds::new(
                        point(x - pen.width / 2., middle - half),
                        size(pen.width, half * 2.),
                    );
                    window.paint_quad(fill(bounds, pen.color));
                };
                if many {
                    any = true;
                    let apex = point(p.x + px(dir * 13. * s), middle);
                    for side in [-half, half] {
                        strokes.move_to(apex);
                        strokes.line_to(point(p.x, middle + side));
                    }
                } else {
                    bar(8., window);
                }
                if optional {
                    let radius = px(3.75 * s);
                    let center = point(p.x + px(dir * 21. * s), middle);
                    window.paint_quad(quad(
                        Bounds::new(
                            center - point(radius, radius),
                            size(radius * 2., radius * 2.),
                        ),
                        radius,
                        canvas_color(),
                        pen.width,
                        pen.color,
                        BorderStyle::Solid,
                    ));
                } else {
                    bar(if many { 19. } else { 13. }, window);
                }
            }
        }
        any
    }

    // ── Cards ──────────────────────────────────────────────────────────────

    /// Around a schema, with its name.
    fn area(
        &self,
        origin: Point<Pixels>,
        schema: usize,
        rect: &Rect,
        window: &mut Window,
        cx: &mut App,
    ) {
        let s = self.scale;
        let tone = ui::tint(schema_tint(schema));
        let bounds = self.on_screen(origin, rect);
        window.paint_quad(quad(
            bounds,
            px(look::GROUP_RADIUS * s),
            look::group_fill(tone),
            px(1.),
            look::group_border(tone),
            BorderStyle::Solid,
        ));
        // As big as it fits over the first cards.
        let room = (self.laid.heading + 14.) * s;
        let size = (13. * s).max(11. * self.unit).min(room / 1.25);
        if size < 7. {
            return;
        }
        let name = self.graph.schemas[schema].clone();
        let width = bounds.size.width - px(24. * s);
        let line = shape(
            &name,
            None,
            size,
            FontWeight::SEMIBOLD,
            tone,
            width,
            window,
            cx,
        );
        let at = bounds.origin + point(px(12. * s), px((room - size * 1.25) / 2. + 2. * s));
        let _ = line.paint(at, px(size * 1.25), TextAlign::Left, None, window, cx);
    }

    fn tone(&self, table: usize) -> Hsla {
        ui::tint(self.graph.tint(&self.catalog, table))
    }

    fn is_dim(&self, table: usize) -> bool {
        let lit = self.lit.as_ref();
        lit.is_some_and(|lit| !lit.tables.contains(&table))
    }

    /// A card's box, over whatever goes under it.
    fn frame(&self, bounds: Bounds<Pixels>, table: usize, radius: f32, window: &mut Window) {
        let tone = self.tone(table);
        let picked = self.picked.and_then(Pick::table) == Some(table);
        let hovered = self.hover.and_then(Pick::table) == Some(table);
        let (mut fill, mut edge) = (look::fill(tone), look::edge_color(tone));
        if hovered {
            (fill, edge) = (look::hover_fill(tone), tone);
        }
        if self.is_dim(table) {
            fill = canvas_color().blend(fill.opacity(0.4));
            edge = edge.opacity(0.35);
        } else {
            fill = canvas_color().blend(fill);
        }
        let mut width = 1.;
        if picked {
            (edge, width) = (ui::accent(), 2.);
        }
        window.paint_quad(quad(
            bounds,
            px(radius),
            fill,
            px(width),
            edge,
            BorderStyle::Solid,
        ));
    }

    /// From far: only its name, as big as it can be read.
    fn far_card(
        &self,
        origin: Point<Pixels>,
        slot: usize,
        rect: &Rect,
        window: &mut Window,
        cx: &mut App,
    ) {
        let bounds = self.on_screen(origin, rect);
        let table = self.laid.tables[slot];
        self.frame(
            bounds,
            table,
            (look::CARD_RADIUS * self.scale).max(3.),
            window,
        );
        let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let size = (13. * self.scale).max(FAR_TEXT * self.unit).min(h - 3.);
        let line = size * 1.12;
        if w < size * 3. || size < 7. {
            return;
        }
        let dim = self.is_dim(table);
        let key = (slot, HEAD, Part::Far, dim);
        let color = ui::fg().opacity(if dim { 0.4 } else { 1. });
        self.keep(key, |texts| {
            // About how many letters fit.
            let letters = ((w - 6.) / (size * 0.56)) as usize;
            let rows = (((h - 2.) / line) as usize).clamp(1, 4);
            let name = &self.catalog.tables[table].id.name;
            for row in broken(name, letters.max(3), rows) {
                texts.push(shape(
                    &row,
                    None,
                    size,
                    FontWeight::SEMIBOLD,
                    color,
                    px(w - 4.),
                    window,
                    cx,
                ));
            }
        });
        let texts = self.texts.borrow();
        let Some(lines) = texts.known.get(&key) else {
            return;
        };
        let mut y = bounds.origin.y + px((h - lines.len() as f32 * line) / 2.);
        for text in lines {
            let x = bounds.origin.x + (bounds.size.width - text.width()) / 2.;
            let _ = text.paint(point(x, y), px(line), TextAlign::Left, None, window, cx);
            y += px(line);
        }
    }

    /// What `make` shapes for `key`, unless it is known already.
    fn keep(&self, key: (usize, usize, Part, bool), make: impl FnOnce(&mut Vec<ShapedLine>)) {
        let known = self.texts.borrow().known.contains_key(&key);
        if !known {
            let mut lines = Vec::new();
            make(&mut lines);
            self.texts.borrow_mut().known.insert(key, lines);
        }
    }

    /// Whole: its name and its columns.
    fn card(
        &self,
        origin: Point<Pixels>,
        slot: usize,
        rect: &Rect,
        visible: &Rect,
        window: &mut Window,
        cx: &mut App,
    ) {
        let s = self.scale;
        let table = self.laid.tables[slot];
        let info = &self.catalog.tables[table];
        let (tone, dim) = (self.tone(table), self.is_dim(table));
        let fade = |color: Hsla| color.opacity(if dim { 0.4 } else { 1. });
        let bounds = self.on_screen(origin, rect);
        let radius = look::CARD_RADIUS * s;
        if !dim {
            window.paint_drop_shadows(bounds, Corners::all(px(radius)), &look::shadow(s));
        }
        self.frame(bounds, table, radius, window);

        // The header.
        let inside = px((radius - 1.).max(0.));
        let header = Bounds::new(
            bounds.origin + point(px(1.), px(1.)),
            size(bounds.size.width - px(2.), px(HEADER * s - 1.)),
        );
        let mut band = fill(header, tone.opacity(if dim { 0.05 } else { 0.14 }));
        band.corner_radii = Corners {
            top_left: inside,
            top_right: inside,
            ..Corners::default()
        };
        window.paint_quad(band);
        window.paint_quad(fill(
            Bounds::new(
                point(header.origin.x, header.bottom() - px(1.)),
                size(header.size.width, px(1.)),
            ),
            tone.opacity(if dim { 0.12 } else { 0.4 }),
        ));
        let icon = match info.kind {
            TableKind::View => IconName::Eye,
            _ => IconName::Table,
        };
        let x = |far: f32| bounds.origin.x + px(far * s);
        let y = |down: f32| bounds.origin.y + px(down * s);
        glyph(
            icon,
            point(x(11.), y(HEADER / 2. - 7.)),
            14. * s,
            fade(tone),
            window,
            cx,
        );
        // From where the columns are hard to read, its name is what is looked
        // for: as big as from farther, and its box says its schema.
        let small = !reaches(s, EASY, self.unit);
        let several = self.graph.several_schemas() && !small;
        let room = px((rect.w - 32. - FOLD - 4.) * s);
        let put = |row: usize,
                   part: Part,
                   text: &str,
                   font: Option<SharedString>,
                   size: f32,
                   weight: FontWeight,
                   color: Hsla,
                   at: Point<Pixels>,
                   room: Pixels,
                   right: bool,
                   window: &mut Window,
                   cx: &mut App| {
            let key = (slot, row, part, dim);
            self.keep(key, |texts| {
                texts.push(shape(text, font, size * s, weight, color, room, window, cx));
            });
            let texts = self.texts.borrow();
            let Some(line) = texts.known.get(&key).and_then(|lines| lines.first()) else {
                return px(0.);
            };
            let at = if right {
                at - point(line.width(), px(0.))
            } else {
                at
            };
            let _ = line.paint(at, px(size * 1.3 * s), TextAlign::Left, None, window, cx);
            line.width()
        };
        let (name_y, name_size) = match (several, small) {
            (true, _) => (5., 12.5),
            (_, false) => (10., 13.),
            (_, true) => {
                let size = (FAR_TEXT * self.unit / s).max(13.);
                ((HEADER - size * 1.3) / 2., size)
            }
        };
        put(
            HEAD,
            Part::Name,
            &info.id.name,
            None,
            name_size,
            FontWeight::SEMIBOLD,
            fade(ui::fg()),
            point(x(32.), y(name_y)),
            room,
            false,
            window,
            cx,
        );
        if several {
            put(
                HEAD,
                Part::Schema,
                &info.id.schema,
                None,
                9.5,
                FontWeight::NORMAL,
                fade(ui::muted()),
                point(x(32.), y(21.5)),
                room,
                false,
                window,
                cx,
            );
        }
        let rows = &self.laid.rows[slot];
        let more = rows.more > 0;
        // Nothing to fold: every column is a key.
        if self.foldable[table] {
            let chevron = match more {
                true => IconName::ChevronRight,
                false => IconName::ChevronDown,
            };
            let at = point(x(rect.w - 22.), y(HEADER / 2. - 6.));
            glyph(chevron, at, 12. * s, fade(ui::muted()), window, cx);
        }

        // Its columns, those in sight: a table may have hundreds.
        let first = ((visible.y - rect.y - HEADER) / COLUMN_ROW).floor().max(0.) as usize;
        let last = ((visible.y + visible.h - rect.y - HEADER) / COLUMN_ROW).ceil();
        let last = (last.max(0.) as usize).min(rows.fields.len());
        let columns = rows.fields.iter().copied().enumerate();
        for (row, column) in columns.take(last).skip(first) {
            let field = &info.fields[column];
            let top = HEADER + row as f32 * COLUMN_ROW;
            let here = Pick::Column(table, column);
            let wash = match (self.picked == Some(here), self.hover == Some(here)) {
                (true, _) => Some(ui::accent().opacity(0.16)),
                (_, true) => Some(ui::fg().opacity(0.07)),
                _ => None,
            };
            if let Some(wash) = wash {
                window.paint_quad(fill(
                    Bounds::new(
                        point(header.origin.x, y(top)),
                        size(header.size.width, px(COLUMN_ROW * s)),
                    ),
                    wash,
                ));
            }
            let key = info.primary.contains(&field.name);
            let points = info.foreign.iter().any(|k| k.columns.contains(&field.name));
            let mark = match (key, points) {
                (true, _) => Some((IconName::KeyRound, ui::warning())),
                (_, true) => Some((IconName::Link, ui::info())),
                _ => None,
            };
            if let Some((icon, color)) = mark {
                let at = point(x(12.), y(top + COLUMN_ROW / 2. - 5.5));
                glyph(icon, at, 11. * s, fade(color), window, cx);
            }
            let mono = Some(ui::mono());
            let code = ui::code_scale();
            let line = y(top + 5.5);
            // The mark of a column that can't be empty; a key never is.
            let mut taken = 10.;
            if !field.nullable && !key {
                put(
                    row,
                    Part::Required,
                    &self.required,
                    mono.clone(),
                    8.5 * code,
                    FontWeight::MEDIUM,
                    fade(ui::faint()),
                    point(x(rect.w - 10.), y(top + 7.5)),
                    px(40. * s),
                    true,
                    window,
                    cx,
                );
                taken += 17. * code;
            }
            let wide = put(
                row,
                Part::Type,
                &field.written,
                mono,
                10. * code,
                FontWeight::NORMAL,
                fade(ui::muted()),
                point(x(rect.w - taken), y(top + 6.5)),
                px(86. * s),
                true,
                window,
                cx,
            );
            let room = px((rect.w - 30. - taken - 8.) * s) - wide;
            put(
                row,
                Part::Name,
                &field.name,
                None,
                12.,
                if key {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                },
                fade(if key || points {
                    ui::fg()
                } else {
                    ui::fg().opacity(0.8)
                }),
                point(x(30.), line),
                room,
                false,
                window,
                cx,
            );
        }
        if more && let Some(text) = self.more.get(&rows.more) {
            let top = HEADER + rows.fields.len() as f32 * COLUMN_ROW;
            put(
                HEAD,
                Part::More,
                text,
                None,
                11.,
                FontWeight::NORMAL,
                fade(ui::muted()),
                point(x(30.), y(top + 6.)),
                room,
                false,
                window,
                cx,
            );
        }
    }
}

fn length(a: Point<Pixels>, b: Point<Pixels>) -> Pixels {
    (a.x - b.x).abs() + (a.y - b.y).abs()
}

/// The canvas' own color, with nothing seen through it.
fn canvas_color() -> Hsla {
    ui::popover_bg().blend(ui::well())
}

/// A color as it is seen on the canvas.
fn solid(color: Hsla) -> Hsla {
    canvas_color().blend(color)
}

/// What draws the runs of the relations, on the screen's own pixels.
struct Pen {
    color: Hsla,
    width: Pixels,
    /// Of the screen, for each of the window's.
    pixels: f32,
}

impl Pen {
    fn new(color: Hsla, width: f32, window: &Window) -> Self {
        let pixels = window.scale_factor();
        Self {
            color,
            width: px((width * pixels).round().max(1.) / pixels),
            pixels,
        }
    }

    /// The top-left corner of the pen when its middle is at `p`.
    fn on_grid(&self, p: Point<Pixels>) -> Point<Pixels> {
        let snap = |v: Pixels| {
            let v = f32::from(v - self.width / 2.);
            px((v * self.pixels).round() / self.pixels)
        };
        point(snap(p.x), snap(p.y))
    }

    /// From `a` to `b` but for the corners at its ends.
    #[allow(clippy::too_many_arguments)]
    fn run(
        &self,
        a: Point<Pixels>,
        b: Point<Pixels>,
        first: Pixels,
        last: Pixels,
        dashed: bool,
        sight: &Bounds<Pixels>,
        window: &mut Window,
    ) {
        let level = (a.y - b.y).abs() < (a.x - b.x).abs();
        let (mut lo, mut hi, before, after, reach) = match level {
            true => (a.x.min(b.x), a.x.max(b.x), a.x < b.x, a.x > b.x, self.width),
            false => (a.y.min(b.y), a.y.max(b.y), a.y < b.y, a.y > b.y, self.width),
        };
        hi += reach;
        if before {
            lo += first;
            hi -= last;
        } else if after {
            lo += last;
            hi -= first;
        }
        // What is far out of sight isn't drawn.
        let (from, to) = match level {
            true => (sight.left(), sight.right()),
            false => (sight.top(), sight.bottom()),
        };
        let piece = |lo: Pixels, hi: Pixels| match level {
            true => Bounds::from_corners(point(lo, a.y), point(hi, a.y + self.width)),
            false => Bounds::from_corners(point(a.x, lo), point(a.x + self.width, hi)),
        };
        if !dashed {
            let (lo, hi) = (lo.max(from), hi.min(to));
            if hi > lo {
                window.paint_quad(fill(piece(lo, hi), self.color));
            }
            return;
        }
        let (on, off) = (px(5.), px(4.));
        let mut at = lo;
        if at < from {
            at += (on + off) * ((from - at) / (on + off)).floor();
        }
        while at < hi.min(to) {
            window.paint_quad(fill(piece(at, (at + on).min(hi)), self.color));
            at += on + off;
        }
    }

    /// The turn that joins the run `a`-`b` with `b`-`c`.
    fn corner(
        &self,
        a: Point<Pixels>,
        b: Point<Pixels>,
        c: Point<Pixels>,
        radius: Pixels,
        strokes: &mut PathBuilder,
    ) {
        let middle = point(self.width / 2., self.width / 2.);
        let towards = |from: Point<Pixels>, to: Point<Pixels>| {
            let step = |from: Pixels, to: Pixels| match (to - from).abs() < px(0.01) {
                true => px(0.),
                false => radius * (to - from).signum(),
            };
            from + point(step(from.x, to.x), step(from.y, to.y)) + middle
        };
        strokes.move_to(towards(b, a));
        strokes.curve_to(towards(b, c), b + middle);
    }
}

fn glyph(icon: IconName, at: Point<Pixels>, side: f32, color: Hsla, window: &mut Window, cx: &App) {
    let bounds = Bounds::new(at, size(px(side), px(side)));
    let _ = window.paint_svg(
        bounds,
        icon.path(),
        None,
        TransformationMatrix::unit(),
        color,
        cx,
    );
}

/// A line of text cut where `room` ends.
#[allow(clippy::too_many_arguments)]
fn shape(
    text: &str,
    font: Option<SharedString>,
    size: f32,
    weight: FontWeight,
    color: Hsla,
    room: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> ShapedLine {
    let mut style = window.text_style().font();
    if let Some(family) = font {
        style.family = family;
    }
    style.weight = weight;
    let text: SharedString = text.replace(['\n', '\r'], " ").into();
    let run = TextRun {
        len: text.len(),
        font: style.clone(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let runs = [run];
    let mut wrapper = cx.text_system().line_wrapper(style, px(size));
    let (text, runs) =
        wrapper.truncate_line(text, room.max(px(1.)), "\u{2026}", &runs, TruncateFrom::End);
    window.text_system().shape_line(text, px(size), &runs, None)
}

/// A name in `rows` lines of `letters` at most, broken where its words are
/// (after `_`, `-` or `.`, and before a capital), and a word longer than a
/// line wherever it ends. The last line takes the rest, and is cut there.
fn broken(name: &str, letters: usize, rows: usize) -> Vec<String> {
    let mut words: Vec<Vec<char>> = vec![Vec::new()];
    let mut before = ' ';
    for c in name.chars() {
        let new =
            matches!(before, '_' | '-' | '.' | ' ') || (c.is_uppercase() && before.is_lowercase());
        let full = words.last().is_some_and(|word| word.len() == letters);
        if (new || full) && words.last().is_some_and(|word| !word.is_empty()) {
            words.push(Vec::new());
        }
        if let Some(word) = words.last_mut() {
            word.push(c);
        }
        before = c;
    }
    let mut lines: Vec<Vec<char>> = Vec::new();
    for word in words {
        let full = lines.len() == rows;
        match lines.last_mut() {
            Some(line) if full || line.len() + word.len() <= letters => line.extend(word),
            _ => lines.push(word),
        }
    }
    let lines = lines.into_iter();
    lines.map(|line| line.into_iter().collect()).collect()
}

#[cfg(test)]
mod tests {
    use super::broken;

    #[test]
    fn a_name_breaks_where_its_words_are() {
        assert_eq!(broken("orders", 8, 3), ["orders"]);
        assert_eq!(broken("order_items", 8, 3), ["order_", "items"]);
        assert_eq!(broken("a_b_c_d", 8, 3), ["a_b_c_d"]);
        assert_eq!(broken("orderItems", 8, 3), ["order", "Items"]);
        assert_eq!(broken("configurations", 8, 2), ["configur", "ations"]);
        // With no more lines the last one has the rest.
        assert_eq!(
            broken("sales_by_region_and_month", 8, 2),
            ["sales_", "by_region_and_month"]
        );
    }
}
