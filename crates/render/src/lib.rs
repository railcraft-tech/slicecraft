//! Pictures: a software renderer for model previews and thumbnails, and
//! PNG output for previews and layers.

#![forbid(unsafe_code)]

mod layer_png;
mod shade;

pub use layer_png::{LayerPng, LayerPngOptions};
pub use shade::{render, SoftwareRenderer, View};

/// `mesh` with one colour per triangle.
pub fn render_colored(
    mesh: &slicecraft_domain::mesh::Mesh,
    colors: &[[u8; 3]],
    width: u32,
    height: u32,
    renderer: &SoftwareRenderer,
) -> Preview {
    shade::render(mesh, width, height, renderer, Some(colors))
}

use anyhow::Result;
use slicecraft_domain::resin::Preview;

/// An RGB picture as PNG.
pub fn preview_png(p: &Preview) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, p.width, p.height);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header()?;
        w.write_image_data(&p.rgb)?;
    }
    Ok(out)
}
