//! A canvas as a picture: an SVG in the theme's colors, and its pixels.

use gentle_core::genui::export::Palette;
use gentle_core::genui::style::Tint;
use gpui_kit::*;

use crate::shared::{backdrop, ui};

/// A theme color as CSS hex.
pub fn hex(color: Hsla) -> String {
    let c = Rgba::from(color);
    let byte = |v: f32| (v.clamp(0., 1.) * 255.).round() as u8;
    format!("#{:02x}{:02x}{:02x}", byte(c.r), byte(c.g), byte(c.b))
}

/// Drawn exports in the theme's colors, as the surface looks.
pub fn palette() -> Palette {
    Palette {
        background: hex(ui::surface()),
        surface: hex(ui::raised()),
        text: hex(ui::fg()),
        muted: hex(ui::muted()),
        border: hex(ui::border_strong()),
        accent: hex(ui::accent()),
        series: [
            ui::info(),
            ui::accent(),
            ui::success(),
            ui::warning(),
            ui::champagne(),
            ui::petal(),
            ui::danger(),
            ui::muted(),
        ]
        .map(hex)
        .to_vec(),
        tints: Tint::ALL.map(|tint| hex(ui::tint(tint))),
        font: "sans-serif".into(),
    }
}

/// The `width` and `height` of an SVG's root element.
pub fn svg_size(svg: &str) -> Option<(f32, f32)> {
    let open = &svg[svg.find("<svg")?..];
    let open = &open[..open.find('>')?];
    let attribute = |name: &str| -> Option<f32> {
        let start = open.find(&format!(" {name}=\""))? + name.len() + 3;
        open[start..].split('"').next()?.parse().ok()
    };
    Some((attribute("width")?, attribute("height")?))
}

/// `svg`, which is `size`, as a PNG of `scale` pixels per unit.
pub fn png(svg: &str, size: (f32, f32), scale: f32) -> Result<Vec<u8>, String> {
    let pixels = ((size.0 * scale) as u32, (size.1 * scale) as u32);
    backdrop::preview::rasterize_at(svg, pixels, scale)?
        .encode_png()
        .map_err(|e| e.to_string())
}
