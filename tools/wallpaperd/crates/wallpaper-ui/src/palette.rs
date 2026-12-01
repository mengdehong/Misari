//! Wallpaper-derived accent, using the same Celebi → Score → HCT pipeline as Matugen.
use crate::{Preview, engine};
use gpui::{Background, Hsla, Rgba, linear_gradient, rgba};
use material_colors::{
    color::Argb,
    hct::Hct,
    palette::TonalPalette,
    quantize::{Quantizer, QuantizerCelebi},
    score::Score,
};

const FALLBACK: Argb = Argb::new(255, 112, 132, 170);
pub const BG: u32 = 0x0c0e13;
pub const CANVAS: u32 = 0x13161d;
pub const PANEL: u32 = 0x191c23;
pub const CARD: u32 = 0x22262f;
pub const LINE: u32 = 0x5e69802e;
pub const TEXT: u32 = 0xedf0f7;
pub const MUTED: u32 = 0x9da6b8;

pub fn mica() -> Background {
    gradient(180.0, rgba(0x1f242ea3), rgba(0x11141ccc))
}

pub fn glass() -> Background {
    gradient(180.0, rgba(0x4d576b5c), rgba(0x141a268a))
}

pub fn gradient(angle: f32, start: impl Into<Hsla>, end: impl Into<Hsla>) -> Background {
    linear_gradient(
        angle,
        gpui::LinearColorStop {
            color: start.into(),
            percentage: 0.0,
        },
        gpui::LinearColorStop {
            color: end.into(),
            percentage: 1.0,
        },
    )
}

fn rgba_image(preview: &Preview) -> Option<image::RgbaImage> {
    let size = preview.size(0);
    let mut rgba = image::RgbaImage::from_raw(
        size.width.into(),
        size.height.into(),
        preview.as_bytes(0)?.to_vec(),
    )?;
    for pixel in rgba.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(rgba)
}

/// Generated on the existing wallpaper-theme worker, only when its preview changes.
/// Blur a small image, then add fine grain after scaling to prevent colour banding.
pub fn ambient(source: &image::RgbaImage) -> Preview {
    let small = image::imageops::resize(source, 96, 64, image::imageops::FilterType::Triangle);
    let blurred = image::imageops::blur(&small, 12.0);
    let mut backdrop =
        image::imageops::resize(&blurred, 864, 576, image::imageops::FilterType::Triangle);
    for (x, y, pixel) in backdrop.enumerate_pixels_mut() {
        let u = x as f32 / 863.0 * 2.0 - 1.0;
        let v = y as f32 / 575.0 * 2.0 - 1.0;
        let opacity = (0.36 - 0.08 * (u * u + v * v)) * (pixel[3] as f32 / 255.0);
        let hash = (x.wrapping_mul(374761393) ^ y.wrapping_mul(668265263)).wrapping_mul(1274126177);
        let grain = ((hash >> 24) as f32 / 255.0 - 0.5) * 3.0;
        for (channel, base) in [12.0, 14.0, 19.0].into_iter().enumerate() {
            pixel[channel] = (base * (1.0 - opacity) + pixel[channel] as f32 * opacity + grain)
                .clamp(0.0, 255.0) as u8;
        }
        pixel[3] = 255;
    }
    engine::render_image(backdrop)
}

pub fn default_accent() -> Hsla {
    from_source(FALLBACK)
}

fn from_source(source: Argb) -> Hsla {
    let hct = Hct::new(source);
    let color = TonalPalette::of(hct.get_hue(), hct.get_chroma().clamp(24.0, 48.0)).tone(80);
    Rgba {
        r: f32::from(color.red) / 255.0,
        g: f32::from(color.green) / 255.0,
        b: f32::from(color.blue) / 255.0,
        a: 1.0,
    }
    .into()
}

pub fn from_preview(preview: &Preview) -> (Hsla, Option<Preview>) {
    let Some(image) = rgba_image(preview) else {
        return (default_accent(), None);
    };
    (accent(&image), Some(ambient(&image)))
}

fn accent(image: &image::RgbaImage) -> Hsla {
    let image = image::imageops::thumbnail(image, 112, 112);
    let pixels: Vec<_> = image
        .pixels()
        .filter(|pixel| pixel[3] == 255)
        .map(|pixel| Argb::new(255, pixel[0], pixel[1], pixel[2]))
        .collect();
    if pixels.is_empty() {
        return default_accent();
    }
    let colors = QuantizerCelebi::quantize(&pixels, 128);
    let source = Score::score(&colors.color_to_count, Some(1), Some(FALLBACK), None)[0];
    from_source(source)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambient_retains_wallpaper_light_without_detail_and_stays_dim() {
        let source = image::RgbaImage::from_fn(96, 64, |x, y| {
            let checker = if (x + y) % 2 == 0 { 80 } else { 0 };
            image::Rgba([
                if x < 48 { 160 + checker } else { checker },
                20,
                if x >= 48 { 160 + checker } else { checker },
                255,
            ])
        });
        let image = rgba_image(&ambient(&source)).unwrap();
        let left = image.get_pixel(240, 320);
        let right = image.get_pixel(720, 320);
        assert!(left[0] > left[2] + 20 && right[2] > right[0] + 20);
        assert!(
            image
                .pixels()
                .all(|p| p[3] == 255 && p[0].max(p[1]).max(p[2]) < 100)
        );
        let neighbor = image.get_pixel(241, 320);
        assert!(
            left[0].abs_diff(neighbor[0]) <= 4,
            "fine source detail must be blurred away"
        );
        assert!(
            image
                .enumerate_pixels()
                .any(|(x, y, p)| x > 0 && p[1] != image.get_pixel(x - 1, y)[1]),
            "grain must survive the blur"
        );
    }

    #[test]
    fn wallpaper_hue_changes_without_sacrificing_button_contrast() {
        let color = |rgba: [u8; 4]| accent(&image::RgbaImage::from_pixel(8, 8, image::Rgba(rgba)));
        let warm: Rgba = color([220, 80, 35, 255]).into();
        let cool: Rgba = color([35, 100, 220, 255]).into();
        assert!(warm.r > warm.b);
        assert!(cool.b > cool.r);
        let luminance = |color: Rgba| {
            let linear = crate::motion::to_linear;
            linear(color.r) * 0.2126 + linear(color.g) * 0.7152 + linear(color.b) * 0.0722
        };
        for accent in [warm, cool, default_accent().into()] {
            assert!((luminance(accent) + 0.05) / (luminance(gpui::rgb(BG)) + 0.05) > 7.0);
        }
        assert_eq!(color([0, 0, 0, 0]), default_accent());
        assert_eq!(color([128, 128, 128, 255]), default_accent());
    }
}
