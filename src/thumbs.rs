//! Images received from the server, made ready for display.

use image::{DynamicImage, imageops::FilterType};

/// Reduces an image (a team's logo…) to `max` pixels at most, with a quality
/// filter: shown small, a large image shrunk by the graphics card comes out
/// jagged. Returns a PNG, or `None` if the image cannot be read.
pub fn downscale_png(bytes: &[u8], max: u32) -> Option<Vec<u8>> {
    let img = image::load_from_memory(bytes).ok()?;
    let img = if img.width() > max || img.height() > max {
        resized(img, |img| img.resize(max, max, FilterType::Lanczos3))
    } else {
        img
    };
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).ok()?;
    Some(out)
}

/// A square image of exactly `side` pixels, cropped around its centre if it
/// is not square. Drawn at that size, pixel for pixel, it needs no scaling by
/// the graphics card, which only does it roughly.
pub fn square_png(bytes: &[u8], side: u32) -> Option<Vec<u8>> {
    let side = side.max(1);
    let img = resized(image::load_from_memory(bytes).ok()?, |img| img.resize_to_fill(side, side, FilterType::Lanczos3));
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).ok()?;
    Some(out)
}

/// Resizes with each colour weighted by its opacity. `image` filters every
/// channel on its own, so the black lying under transparent pixels bleeds
/// into their neighbours: a logo with a clear margin got a grey line along it.
fn resized(img: DynamicImage, resize: impl Fn(&DynamicImage) -> DynamicImage) -> DynamicImage {
    if !img.color().has_alpha() {
        return resize(&img);
    }
    let mut weighted = img.into_rgba32f();
    for pixel in weighted.pixels_mut() {
        let [r, g, b, alpha] = &mut pixel.0;
        for colour in [r, g, b] {
            *colour *= *alpha;
        }
    }
    let mut out = resize(&DynamicImage::ImageRgba32F(weighted)).into_rgba32f();
    for pixel in out.pixels_mut() {
        let [r, g, b, alpha] = &mut pixel.0;
        if *alpha > 0. {
            for colour in [r, g, b] {
                *colour = (*colour / *alpha).min(1.);
            }
        }
    }
    DynamicImage::ImageRgba8(DynamicImage::ImageRgba32F(out).into_rgba8())
}

#[cfg(test)]
mod tests {
    use super::{downscale_png, square_png};

    #[test]
    fn an_icon_is_made_square_at_the_size_asked() {
        let wide = image::RgbaImage::from_pixel(300, 120, image::Rgba([10, 20, 30, 255]));
        let mut png = Vec::new();
        wide.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let icon = image::load_from_memory(&square_png(&png, 40).unwrap()).unwrap();
        assert_eq!((icon.width(), icon.height()), (40, 40));
        assert!(square_png(b"not an image", 40).is_none());
    }

    /// A white card set off-centre in a transparent square, as a team's logo
    /// can be: once resized and laid over white, it must stay white all over.
    #[test]
    fn a_clear_margin_leaves_no_dark_line_along_it() {
        let mut logo = image::RgbaImage::from_pixel(128, 128, image::Rgba([0, 0, 0, 0]));
        for (x, y, pixel) in logo.enumerate_pixels_mut() {
            if (15..121).contains(&x) && (8..124).contains(&y) {
                *pixel = image::Rgba([255, 255, 255, 255]);
            }
        }
        let over_white = |png: Vec<u8>| {
            let icon = image::load_from_memory(&png).unwrap().to_rgba8();
            icon.pixels()
                .map(|p| {
                    let alpha = p.0[3] as f32 / 255.;
                    (p.0[0] as f32 * alpha + 255. * (1. - alpha)).round() as u8
                })
                .min()
                .unwrap()
        };
        let mut png = Vec::new();
        logo.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        for side in [40, 50, 80] {
            let darkest = over_white(square_png(&png, side).unwrap());
            assert!(darkest >= 250, "a pixel as dark as {darkest} at {side} px");
        }
        let darkest = over_white(downscale_png(&png, 50).unwrap());
        assert!(darkest >= 250, "a pixel as dark as {darkest} once reduced");
    }

    #[test]
    fn a_large_logo_is_reduced_keeping_its_proportions() {
        let big = image::RgbaImage::from_pixel(600, 300, image::Rgba([10, 20, 30, 255]));
        let mut png = Vec::new();
        big.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let small = image::load_from_memory(&downscale_png(&png, 96).unwrap()).unwrap();
        assert_eq!((small.width(), small.height()), (96, 48));
        assert!(downscale_png(b"not an image", 96).is_none());
    }
}
