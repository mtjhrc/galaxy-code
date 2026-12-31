//! Shared limits for user attachments and executor image reads.
use super::EncodedImage;
use super::PromptImageMode;
use super::load_for_prompt_bytes;
use image::ImageFormat;
use std::path::Path;

pub const MAX_BYTES: usize = 10 * 1024 * 1024;

pub fn encode(path: &Path, bytes: Vec<u8>) -> std::io::Result<EncodedImage> {
    use std::io::Cursor;
    use std::io::Error;
    use std::io::ErrorKind::InvalidData;
    if bytes.len() > MAX_BYTES {
        return Err(Error::new(InvalidData, "Image exceeds 10 MiB"));
    }
    let format = image::guess_format(&bytes).map_err(|e| Error::new(InvalidData, e))?;
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP | ImageFormat::Gif
    ) {
        return Err(Error::new(InvalidData, "Expected PNG, JPEG, WebP or GIF"));
    }
    let (width, height) = image::ImageReader::with_format(Cursor::new(&bytes), format)
        .into_dimensions()
        .map_err(|e| Error::new(InvalidData, e))?;
    if u64::from(width) * u64::from(height) > 32_000_000 {
        return Err(Error::new(InvalidData, "Image exceeds 32 megapixels"));
    }
    let image = load_for_prompt_bytes(path, bytes, PromptImageMode::ResizeToFit)
        .map_err(|e| Error::new(InvalidData, e))?;
    if image.bytes.len() > MAX_BYTES {
        return Err(Error::new(InvalidData, "Encoded image exceeds 10 MiB"));
    }
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_invalid_and_oversized_attachments() {
        for data in [vec![0; MAX_BYTES + 1], b"not an image".to_vec()] {
            let error = encode(Path::new("example.png"), data).unwrap_err();
            assert!(matches!(error.kind(), std::io::ErrorKind::InvalidData));
        }
    }
}
