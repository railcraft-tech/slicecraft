//! Pictures: a software renderer for model previews and thumbnails, and
//! PNG output for previews and layers.

#![forbid(unsafe_code)]

mod layer_png;
mod shade;
mod strokes;

pub use layer_png::{LayerPng, LayerPngOptions};
pub use shade::{downscale, draw_grid, render, render_items, Item, SoftwareRenderer, View};
pub use strokes::draw_strokes;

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

use anyhow::{bail, Context, Result};
use slicecraft_domain::resin::Preview;

/// The largest picture [`read_png`] takes, in pixels.
pub const MAX_PICTURE: u32 = 8192;

/// A PNG as RGB, any colour type or bit depth (alpha is dropped, palettes
/// and grey are expanded).
pub fn read_png(bytes: &[u8]) -> Result<Preview> {
    let mut decoder = png::Decoder::new(bytes);
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().context("not a PNG")?;
    let (w, h) = (reader.info().width, reader.info().height);
    if w > MAX_PICTURE || h > MAX_PICTURE {
        bail!("the picture is {w} x {h}; at most {MAX_PICTURE} pixels a side");
    }
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader
        .next_frame(&mut buf)
        .context("cannot decode the PNG")?;
    let channels = info.color_type.samples();
    let mut out = Preview::blank(info.width, info.height);
    for (i, px) in buf[..info.buffer_size()].chunks_exact(channels).enumerate() {
        let rgb = match channels {
            1 | 2 => [px[0]; 3],
            _ => [px[0], px[1], px[2]],
        };
        out.rgb[i * 3..i * 3 + 3].copy_from_slice(&rgb);
    }
    Ok(out)
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_png_reads_back_as_rgb() {
        let mut p = Preview::blank(3, 2);
        p.rgb[3..6].copy_from_slice(&[200, 10, 20]);
        let back = read_png(&preview_png(&p).unwrap()).unwrap();
        assert_eq!((back.width, back.height), (3, 2));
        assert_eq!(back.pixel(1, 0), [200, 10, 20]);
        assert!(read_png(b"not a png").is_err());
    }
}
