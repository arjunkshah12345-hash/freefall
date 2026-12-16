//! Screen geometry and a downscaled JPEG of one display.

use anyhow::Context;
use freefall_core::{Image, Rect};
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ImageEncoder};
use xcap::Monitor;

use crate::pure::jpeg_size;

#[derive(Clone)]
pub struct Screen {
    pub rect: Rect,
    pub primary: bool,
    index: usize,
}

pub fn screens() -> anyhow::Result<Vec<Screen>> {
    let monitors = Monitor::all().context("listing displays")?;
    let mut out = Vec::with_capacity(monitors.len());
    for (index, m) in monitors.iter().enumerate() {
        let logical = Rect {
            x: m.x().context("display x")? as f64,
            y: m.y().context("display y")? as f64,
            w: m.width().context("display width")? as f64,
            h: m.height().context("display height")? as f64,
        };
        // xcap 0.10 divides Linux monitor geometry by scale_factor. X11 and
        // AT-SPI Screen coordinates are physical pixels, so multiply back.
        #[cfg(target_os = "linux")]
        let rect = {
            let scale = m.scale_factor().context("display scale")?;
            crate::pure::scale_rect(logical, scale)
        };
        #[cfg(not(target_os = "linux"))]
        let rect = logical;
        if rect.w < 1.0 || rect.h < 1.0 {
            continue;
        }
        out.push(Screen {
            rect,
            primary: m.is_primary().unwrap_or(false),
            index,
        });
    }
    if out.is_empty() {
        anyhow::bail!("no displays");
    }
    if !out.iter().any(|s| s.primary) {
        out[0].primary = true;
    }
    Ok(out)
}

pub fn containing(screens: &[Screen], anchor: Option<Rect>) -> Screen {
    if let Some(a) = anchor {
        let (cx, cy) = a.center();
        if let Some(s) = screens.iter().find(|s| {
            cx >= s.rect.x && cx < s.rect.x + s.rect.w && cy >= s.rect.y && cy < s.rect.y + s.rect.h
        }) {
            return s.clone();
        }
    }
    screens
        .iter()
        .find(|s| s.primary)
        .unwrap_or(&screens[0])
        .clone()
}

pub fn grab(screen: &Screen) -> anyhow::Result<Image> {
    let monitors = Monitor::all().context("listing displays")?;
    let mon = monitors.get(screen.index).context("display disappeared")?;
    let rgba = mon.capture_image().context("screen capture")?;
    let (nw, nh) = jpeg_size(rgba.width(), rgba.height());
    let rgba = if nw != rgba.width() || nh != rgba.height() {
        image::imageops::resize(&rgba, nw, nh, image::imageops::FilterType::Triangle)
    } else {
        rgba
    };
    let rgb = DynamicImage::ImageRgba8(rgba).into_rgb8();
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, 70)
        .write_image(
            rgb.as_raw(),
            rgb.width(),
            rgb.height(),
            image::ExtendedColorType::Rgb8,
        )
        .context("jpeg encode")?;
    Ok(Image {
        jpeg,
        width: rgb.width(),
        height: rgb.height(),
    })
}

#[allow(dead_code)]
pub fn displays_present() -> bool {
    Monitor::all().map(|m| !m.is_empty()).unwrap_or(false)
}
