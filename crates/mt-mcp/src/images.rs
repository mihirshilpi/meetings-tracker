//! Small previews of the stored snapshot JPEGs.

use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;

/// Width of a preview in pixels.
pub const PREVIEW_WIDTH: u32 = 512;
const PREVIEW_QUALITY: u8 = 70;

/// `jpeg` scaled down to [`PREVIEW_WIDTH`] (never up), re-encoded as JPEG. `None` when it cannot be decoded.
pub(crate) fn preview_jpeg(jpeg: &[u8]) -> Option<Vec<u8>> {
    let img = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg).ok()?;
    let img = if img.width() > PREVIEW_WIDTH {
        let h =
            (u64::from(img.height()) * u64::from(PREVIEW_WIDTH) / u64::from(img.width())).max(1);
        img.resize_exact(
            PREVIEW_WIDTH,
            u32::try_from(h).unwrap_or(u32::MAX),
            FilterType::Triangle,
        )
    } else {
        img
    };
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(Cursor::new(&mut out), PREVIEW_QUALITY)
        .encode_image(&img.to_rgb8())
        .ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbImage::from_fn(w, h, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, 128])
        });
        let mut out = Vec::new();
        JpegEncoder::new_with_quality(Cursor::new(&mut out), 90)
            .encode_image(&img)
            .expect("encode");
        out
    }

    #[test]
    fn previews_shrink_wide_images_and_keep_the_aspect() {
        let small = preview_jpeg(&jpeg(1920, 1080)).expect("preview");
        let img = image::load_from_memory(&small).expect("decode");
        assert_eq!((img.width(), img.height()), (512, 288));
    }

    #[test]
    fn small_images_are_not_enlarged_and_garbage_is_none() {
        let small = preview_jpeg(&jpeg(320, 200)).expect("preview");
        let img = image::load_from_memory(&small).expect("decode");
        assert_eq!((img.width(), img.height()), (320, 200));
        assert!(preview_jpeg(b"not a jpeg").is_none());
    }
}
