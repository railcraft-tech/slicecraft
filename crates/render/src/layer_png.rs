//! A layer as a greyscale PNG, written row by row from runs, so even a
//! 15120 x 6230 layer needs only one row of memory.

use std::io::Write;

use anyhow::Result;
use slicecraft_domain::resin::RunSink;

#[derive(Debug, Clone, Copy, Default)]
pub struct LayerPngOptions {
    /// Keep every n-th pixel in both directions; 1 keeps all.
    pub step: u32,
    /// Crop to `[x0, y0, x1, y1]` before stepping.
    pub crop: Option<[u32; 4]>,
}

/// A [`RunSink`] that writes a PNG as the rows arrive.
pub struct LayerPng<W: Write + 'static> {
    writer: png::StreamWriter<'static, W>,
    row: Vec<u8>,
    /// Source row the buffer holds.
    current: u32,
    window: [u32; 4],
    step: u32,
    error: Option<anyhow::Error>,
}

impl<W: Write + 'static> LayerPng<W> {
    pub fn new(out: W, width: u32, height: u32, options: LayerPngOptions) -> Result<Self> {
        let step = options.step.max(1);
        let window = options.crop.unwrap_or([0, 0, width, height]);
        let window = [
            window[0].min(width),
            window[1].min(height),
            window[2].min(width).max(window[0].min(width) + 1),
            window[3].min(height).max(window[1].min(height) + 1),
        ];
        let out_w = (window[2] - window[0]).div_ceil(step);
        let out_h = (window[3] - window[1]).div_ceil(step);
        let mut enc = png::Encoder::new(out, out_w, out_h);
        enc.set_color(png::ColorType::Grayscale);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Fast);
        let writer = enc.write_header()?.into_stream_writer()?;
        Ok(Self {
            writer,
            row: vec![0; out_w as usize],
            current: window[1],
            window,
            step,
            error: None,
        })
    }

    pub fn size(&self) -> (u32, u32) {
        (
            (self.window[2] - self.window[0]).div_ceil(self.step),
            (self.window[3] - self.window[1]).div_ceil(self.step),
        )
    }

    fn kept(&self, y: u32) -> bool {
        y >= self.window[1] && y < self.window[3] && (y - self.window[1]).is_multiple_of(self.step)
    }

    /// Write out every row before `y`.
    fn advance(&mut self, y: u32) {
        while self.current < y.min(self.window[3]) {
            if self.kept(self.current) && self.error.is_none() {
                if let Err(err) = self.writer.write_all(&self.row) {
                    self.error = Some(err.into());
                }
                self.row.iter_mut().for_each(|v| *v = 0);
            }
            self.current += 1;
        }
    }

    pub fn finish(mut self) -> Result<()> {
        self.advance(self.window[3]);
        if let Some(err) = self.error {
            return Err(err);
        }
        self.writer.finish()?;
        Ok(())
    }
}

impl<W: Write + 'static> RunSink for LayerPng<W> {
    fn run(&mut self, y: u32, x: u32, len: u32, value: u8) {
        self.advance(y);
        if !self.kept(y) {
            return;
        }
        let [x0, _, x1, _] = self.window;
        let (start, end) = (x.max(x0), (x + len).min(x1));
        let mut px = start;
        // First kept column at or after `start`.
        let offset = (px - x0) % self.step;
        if offset != 0 {
            px += self.step - offset;
        }
        while px < end {
            self.row[((px - x0) / self.step) as usize] = value;
            px += self.step;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Default)]
    struct Shared(std::rc::Rc<std::cell::RefCell<Vec<u8>>>);

    impl Write for Shared {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.borrow_mut().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_layer_png_has_its_size_and_pixels() {
        let buf = Shared::default();
        let mut png = LayerPng::new(
            buf.clone(),
            100,
            50,
            LayerPngOptions {
                step: 2,
                crop: None,
            },
        )
        .unwrap();
        assert_eq!(png.size(), (50, 25));
        png.run(10, 20, 10, 255);
        png.run(12, 0, 100, 128);
        png.finish().unwrap();
        let bytes = buf.0.borrow().clone();
        let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        let mut reader = decoder.read_info().unwrap();
        let mut img = vec![0; reader.output_buffer_size()];
        let info = reader.next_frame(&mut img).unwrap();
        assert_eq!((info.width, info.height), (50, 25));
        assert_eq!(img[5 * 50 + 10], 255);
        assert_eq!(img[5 * 50 + 15], 0);
        assert_eq!(img[6 * 50 + 49], 128);
        assert_eq!(img[7 * 50], 0);
    }
}
