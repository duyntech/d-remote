use anyhow::{anyhow, Context, Result};
use jpeg_encoder::{ColorType, Encoder};
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;
use zune_jpeg::JpegDecoder;

/// Encode tightly-packed RGB24 pixels to JPEG bytes.
pub fn encode_jpeg_rgb(rgb: &[u8], width: u16, height: u16, quality: u8) -> Result<Vec<u8>> {
    let quality = quality.clamp(10, 95);
    let mut out = Vec::with_capacity((width as usize * height as usize) / 8);
    let encoder = Encoder::new(&mut out, quality);
    encoder
        .encode(rgb, width, height, ColorType::Rgb)
        .context("JPEG encode failed")?;
    Ok(out)
}

/// Decode JPEG bytes directly into tightly-packed RGBA32 pixels for GPU/egui upload.
pub fn decode_jpeg_to_rgba(data: &[u8]) -> Result<(u16, u16, Vec<u8>)> {
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut decoder = JpegDecoder::new_with_options(data, options);
    let pixels = decoder
        .decode()
        .map_err(|e| anyhow!("JPEG decode failed: {:?}", e))?;
    let info = decoder
        .info()
        .ok_or_else(|| anyhow!("JPEG decoder missing image info"))?;
    Ok((info.width, info.height, pixels))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_jpeg_encode_decode_roundtrip() {
        let w = 64u16;
        let h = 48u16;
        let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
        for y in 0..h {
            for x in 0..w {
                rgb.push((x * 4) as u8);
                rgb.push((y * 5) as u8);
                rgb.push(128);
            }
        }
        let encoded = encode_jpeg_rgb(&rgb, w, h, 80).unwrap();
        assert!(!encoded.is_empty());

        let (dw, dh, rgba) = decode_jpeg_to_rgba(&encoded).unwrap();
        assert_eq!((dw, dh), (w, h));
        assert_eq!(rgba.len(), (w as usize) * (h as usize) * 4);
    }
}
