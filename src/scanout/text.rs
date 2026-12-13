//! Bitmap text in ordinary pixel RAM. No privileges, allocation, or display
//! device required. Unrecognized bytes render as `?` (not a UTF-8 terminal).

use super::Mode;

// Public domain: Daniel Hepper's font8x8_basic, based on Marcel Sondaar's
// public-domain IBM VGA font. https://github.com/dhepper/font8x8
const FONT: &[u8; 1024] = include_bytes!("font8x8.bin");

#[derive(Debug, PartialEq, Eq)]
pub struct InvalidSurface;

pub struct TextConsole<'a> {
    pixels: &'a mut [u32],
    mode: Mode,
    stride: usize,
    scale: usize,
    fg: u32,
    bg: u32,
    col: usize,
    row: usize,
}

impl<'a> TextConsole<'a> {
    /// Colors are packed pixel words in `mode.format`.
    pub fn new(
        pixels: &'a mut [u32],
        mode: Mode,
        stride: usize,
        scale: usize,
        fg: u32,
        bg: u32,
    ) -> Result<Self, InvalidSurface> {
        let cell = scale
            .checked_mul(8)
            .filter(|&n| n != 0)
            .ok_or(InvalidSurface)?;
        if mode.width < cell
            || mode.height < cell
            || stride < mode.width
            || stride
                .checked_mul(mode.height)
                .is_none_or(|n| n > pixels.len())
        {
            return Err(InvalidSurface);
        }
        Ok(Self {
            pixels,
            mode,
            stride,
            scale,
            fg,
            bg,
            col: 0,
            row: 0,
        })
    }

    pub fn clear(&mut self) {
        for y in 0..self.mode.height {
            self.pixels[y * self.stride..y * self.stride + self.mode.width].fill(self.bg);
        }
        self.col = 0;
        self.row = 0;
    }

    /// Pixel backing for presentation. For a packed scanout, use a packed stride.
    pub fn pixels(&self) -> &[u32] {
        &self.pixels[..self.stride * self.mode.height]
    }

    pub fn set_foreground(&mut self, color: u32) {
        self.fg = color;
    }

    pub fn write_bytes(&mut self, bytes: &[u8]) {
        let cell = 8 * self.scale;
        let cols = self.mode.width / cell;
        let rows = self.mode.height / cell;
        for &byte in bytes {
            match byte {
                b'\r' => {
                    self.col = 0;
                    continue;
                }
                b'\n' => {
                    self.col = 0;
                    self.row += 1;
                }
                _ if self.col == cols => {
                    self.col = 0;
                    self.row += 1;
                }
                _ => {}
            }
            if self.row == rows {
                let width = self.mode.width;
                for y in 0..(rows - 1) * cell {
                    let src = (y + cell) * self.stride;
                    self.pixels.copy_within(src..src + width, y * self.stride);
                }
                for y in (rows - 1) * cell..rows * cell {
                    self.pixels[y * self.stride..y * self.stride + width].fill(self.bg);
                }
                self.row -= 1;
            }
            if byte == b'\n' {
                continue;
            }
            let glyph = usize::from(if (32..127).contains(&byte) {
                byte
            } else {
                b'?'
            });
            let x = self.col * cell;
            let y = self.row * cell;
            for dy in 0..cell {
                let line = FONT[glyph * 8 + dy / self.scale];
                let start = (y + dy) * self.stride + x;
                for dx in 0..cell {
                    self.pixels[start + dx] = if line & (1 << (dx / self.scale)) != 0 {
                        self.fg
                    } else {
                        self.bg
                    };
                }
            }
            self.col += 1;
        }
    }
}

impl core::fmt::Write for TextConsole<'_> {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        self.write_bytes(text.as_bytes());
        Ok(())
    }
}
