//! A bitmap GDI can draw into and we can read, 32 bits per pixel.

use super::Area;
use crate::frame::Picture;
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GdiFlush, GetDC, ReleaseDC,
    SelectObject, SetStretchBltMode, StretchBlt, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    HALFTONE, HBITMAP, HDC, HGDIOBJ, SRCCOPY,
};

pub struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut u8,
    width: usize,
    height: usize,
}

impl Canvas {
    pub fn new(width: i32, height: i32) -> Result<Canvas, String> {
        if width <= 0 || height <= 0 {
            return Err("nothing to draw on".into());
        }

        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // negative: rows from the top
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();

        unsafe {
            let dc = CreateCompatibleDC(None);
            let bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0);

            match bitmap {
                Ok(bitmap) if !bits.is_null() => Ok(Canvas {
                    dc,
                    bitmap,
                    previous: SelectObject(dc, bitmap.into()),
                    bits: bits.cast(),
                    width: width as usize,
                    height: height as usize,
                }),
                _ => {
                    let _ = DeleteDC(dc);

                    Err(format!("could not create a {width}x{height} bitmap"))
                }
            }
        }
    }

    /// Keeps the bitmap when the size did not change.
    pub fn resize(&mut self, width: i32, height: i32) -> Result<(), String> {
        if (self.width, self.height) != (width as usize, height as usize) {
            *self = Canvas::new(width, height)?;
        }

        Ok(())
    }

    pub fn dc(&self) -> HDC {
        self.dc
    }

    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    pub fn pixels(&self) -> &[u8] {
        // GDI may still be drawing, the flush waits for it
        unsafe {
            let _ = GdiFlush();

            std::slice::from_raw_parts(self.bits, self.width * self.height * 4)
        }
    }

    pub fn pixels_mut(&mut self) -> &mut [u8] {
        unsafe {
            let _ = GdiFlush();

            std::slice::from_raw_parts_mut(self.bits, self.width * self.height * 4)
        }
    }

    pub fn picture(&self) -> Picture<'_> {
        Picture {
            width: self.width,
            height: self.height,
            pixels: self.pixels(),
        }
    }

    /// Copies a part of the desktop, as it is on the screen.
    pub fn copy_desktop(&mut self, area: &Area) -> Result<(), String> {
        self.resize(area.width, area.height)?;

        unsafe {
            let desktop = GetDC(None);
            let result = BitBlt(
                self.dc,
                0,
                0,
                area.width,
                area.height,
                Some(desktop),
                area.left,
                area.top,
                SRCCOPY,
            );

            ReleaseDC(None, desktop);

            result.map_err(|error| format!("could not copy the screen: {error}"))
        }
    }

    /// Copies a part of another canvas and fills this one with it.
    pub fn stretch_part(
        &mut self,
        from: &Canvas,
        part: &Area,
        width: i32,
        height: i32,
    ) -> Result<(), String> {
        self.resize(width, height)?;

        let is_copied = unsafe {
            SetStretchBltMode(self.dc, HALFTONE);

            StretchBlt(
                self.dc,
                0,
                0,
                width,
                height,
                Some(from.dc),
                part.left,
                part.top,
                part.width,
                part.height,
                SRCCOPY,
            )
        };

        if is_copied.as_bool() {
            Ok(())
        } else {
            Err("could not copy a bitmap".into())
        }
    }

    /// A smaller copy for the picker.
    pub fn shrink(&self, max_width: usize, max_height: usize) -> Result<Canvas, String> {
        let (width, height) = crate::frame::fit(self.width, self.height, max_width, max_height);
        let mut small = Canvas::new(2, 2)?;
        let whole = Area {
            left: 0,
            top: 0,
            width: self.width as i32,
            height: self.height as i32,
        };

        small.stretch_part(self, &whole, width as i32, height as i32)?;

        Ok(small)
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}
