//! Public image representation (P6/15 B5/B8). Re-encode decoded pixels; never forward the
//! source's container, metadata, application data or trailing bytes to a public reader.

use std::io::{self, Cursor, Write};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use bytes::Bytes;
use image::codecs::{
    gif::{GifDecoder, GifEncoder},
    jpeg::JpegEncoder,
    png::{PngDecoder, PngEncoder},
    webp::{WebPDecoder, WebPEncoder},
};
use image::{
    AnimationDecoder, DynamicImage, ExtendedColorType, Frame, ImageDecoder, ImageEncoder, Limits,
    RgbaImage,
};
use tokio::sync::Semaphore;

const MAX_DIMENSION: u32 = 8192;
const MAX_PIXELS: u64 = 32_000_000;
const MAX_FRAMES: usize = 128;
const MAX_OBJECT_BYTES: usize = 26_214_400;
const MAX_WORKERS: usize = 2;
const MAX_FRAME_DELAY_MS: u32 = 60_000;

/// Invalid, unsupported or resource-bounded image information; never includes source data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ImageError {
    /// The original is malformed, truncated or not the declared image type.
    #[error("invalid or unsupported public image")]
    Invalid,
    /// Image, frame, output or allocation limit.
    #[error("public image exceeds a limit")]
    Limit,
    /// The shared worker budget or call deadline expired.
    #[error("public image validation deadline expired")]
    Deadline,
}

/// A fresh container containing only validated pixels and safe frame timing.
pub struct Derivative {
    /// Exact passive output type (the source's admitted media type).
    pub content_type: &'static str,
    /// Bounded encoded bytes to store under a separate immutable private key.
    pub bytes: Bytes,
}

fn check_time(deadline: Instant) -> Result<(), ImageError> {
    if Instant::now() >= deadline {
        Err(ImageError::Deadline)
    } else {
        Ok(())
    }
}

fn pixels(width: u32, height: u32) -> Result<u64, ImageError> {
    let count = u64::from(width) * u64::from(height);
    if width == 0
        || height == 0
        || width > MAX_DIMENSION
        || height > MAX_DIMENSION
        || count > MAX_PIXELS
    {
        return Err(ImageError::Limit);
    }
    Ok(count)
}

fn limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(MAX_PIXELS * 8);
    limits
}

fn codec(error: image::ImageError) -> ImageError {
    match error {
        image::ImageError::Limits(_) => ImageError::Limit,
        _ => ImageError::Invalid,
    }
}

struct Output {
    bytes: Vec<u8>,
    maximum: usize,
    deadline: Instant,
    refusal: Option<ImageError>,
}
impl Output {
    fn new(maximum: usize, deadline: Instant) -> Self {
        Self {
            bytes: Vec::new(),
            maximum,
            deadline,
            refusal: None,
        }
    }
    fn finish(self, result: Result<(), ImageError>) -> Result<Bytes, ImageError> {
        if let Some(error) = self.refusal {
            return Err(error);
        }
        result?;
        check_time(self.deadline)?;
        if self.bytes.is_empty() {
            return Err(ImageError::Invalid);
        }
        Ok(Bytes::from(self.bytes))
    }
}
impl Write for Output {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let result = check_time(self.deadline).and_then(|()| {
            if data.len() > self.maximum.saturating_sub(self.bytes.len()) {
                Err(ImageError::Limit)
            } else {
                Ok(())
            }
        });
        if let Err(error) = result {
            self.refusal = Some(error);
            return Err(io::Error::other("public image output refused"));
        }
        self.bytes.extend_from_slice(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn image(decoder: impl ImageDecoder, deadline: Instant) -> Result<RgbaImage, ImageError> {
    let (width, height) = decoder.dimensions();
    pixels(width, height)?;
    check_time(deadline)?;
    let result = DynamicImage::from_decoder(decoder)
        .map_err(codec)?
        .into_rgba8();
    check_time(deadline)?;
    Ok(result)
}

fn animation(
    frames: image::Frames<'_>,
    width: u32,
    height: u32,
    expected: usize,
    extra_pixels: u64,
    deadline: Instant,
) -> Result<Vec<Frame>, ImageError> {
    let per_frame = pixels(width, height)?;
    if expected == 0
        || expected > MAX_FRAMES
        || per_frame * expected as u64 > MAX_PIXELS.saturating_sub(extra_pixels)
    {
        return Err(ImageError::Limit);
    }
    let mut decoded = Vec::with_capacity(expected);
    for frame in frames.take(expected) {
        check_time(deadline)?;
        let frame = frame.map_err(codec)?;
        if frame.left() != 0 || frame.top() != 0 || frame.buffer().dimensions() != (width, height) {
            return Err(ImageError::Invalid);
        }
        decoded.push(frame);
    }
    if decoded.len() != expected {
        return Err(ImageError::Invalid);
    }
    Ok(decoded)
}

fn delay(frame: &Frame) -> u32 {
    let (numerator, denominator) = frame.delay().numer_denom_ms();
    numerator
        .checked_div(denominator)
        .unwrap_or(0)
        .clamp(1, MAX_FRAME_DELAY_MS)
}

// Validate PNG framing and CRC before decoding. Drop ancillary data before the decoder can
// inflate text or profiles. Only pixel/framing chunks enter the decoder; the encoder never
// receives them. The fallback image of APNG is independently validated if it is not frame one.
fn png_pixels(source: &[u8], deadline: Instant) -> Result<(Vec<u8>, bool, usize), ImageError> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    if !source.starts_with(SIGNATURE) {
        return Err(ImageError::Invalid);
    }
    let mut clean = SIGNATURE.to_vec();
    let mut remaining = &source[SIGNATURE.len()..];
    let mut idat = false;
    let mut default_is_frame = false;
    let mut declared_frames = None;
    let mut frame_controls = 0;
    while !remaining.is_empty() {
        check_time(deadline)?;
        let header = remaining.get(..8).ok_or(ImageError::Invalid)?;
        let length =
            u32::from_be_bytes(header[..4].try_into().map_err(|_| ImageError::Invalid)?) as usize;
        let chunk = remaining
            .get(..length.checked_add(12).ok_or(ImageError::Invalid)?)
            .ok_or(ImageError::Invalid)?;
        let kind = &header[4..];
        let crc = u32::from_be_bytes(
            chunk[length + 8..]
                .try_into()
                .map_err(|_| ImageError::Invalid)?,
        );
        if crc32fast::hash(&chunk[4..length + 8]) != crc {
            return Err(ImageError::Invalid);
        }
        match kind {
            b"IHDR" if clean.len() == SIGNATURE.len() && length == 13 => {
                let width =
                    u32::from_be_bytes(chunk[8..12].try_into().map_err(|_| ImageError::Invalid)?);
                let height =
                    u32::from_be_bytes(chunk[12..16].try_into().map_err(|_| ImageError::Invalid)?);
                pixels(width, height)?;
                clean.extend_from_slice(chunk);
            }
            b"PLTE" | b"tRNS" | b"fdAT" => clean.extend_from_slice(chunk),
            b"acTL" if length == 8 && declared_frames.is_none() && !idat => {
                let count =
                    u32::from_be_bytes(chunk[8..12].try_into().map_err(|_| ImageError::Invalid)?)
                        as usize;
                if count == 0 || count > MAX_FRAMES {
                    return Err(ImageError::Limit);
                }
                declared_frames = Some(count);
                clean.extend_from_slice(chunk);
            }
            b"fcTL" if length == 26 && declared_frames.is_some() => {
                frame_controls += 1;
                if frame_controls > MAX_FRAMES {
                    return Err(ImageError::Limit);
                }
                if !idat {
                    default_is_frame = true;
                }
                clean.extend_from_slice(chunk);
            }
            b"IDAT" => {
                idat = true;
                clean.extend_from_slice(chunk);
            }
            b"IEND" if length == 0 && idat => {
                clean.extend_from_slice(chunk);
                if frame_controls != declared_frames.unwrap_or(0) {
                    return Err(ImageError::Invalid);
                }
                return Ok((clean, default_is_frame, frame_controls));
            }
            _ if kind[0].is_ascii_lowercase() => {}
            _ => return Err(ImageError::Invalid),
        }
        remaining = &remaining[chunk.len()..];
    }
    Err(ImageError::Invalid)
}

fn png_derivative(source: &[u8], out: &mut Output, deadline: Instant) -> Result<(), ImageError> {
    let (clean, default_is_frame, frame_count) = png_pixels(source, deadline)?;
    let decoder =
        PngDecoder::with_limits(Cursor::new(clean.as_slice()), limits()).map_err(codec)?;
    let (width, height) = decoder.dimensions();
    let count = pixels(width, height)?;
    if !decoder.is_apng().map_err(codec)? {
        let rgba = image(decoder, deadline)?;
        return PngEncoder::new(out)
            .write_image(rgba.as_raw(), width, height, ExtendedColorType::Rgba8)
            .map_err(codec);
    }
    let extra = if default_is_frame { 0 } else { count };
    if count * frame_count as u64 > MAX_PIXELS.saturating_sub(extra) {
        return Err(ImageError::Limit);
    }
    let decoder = if default_is_frame {
        decoder
    } else {
        image(decoder, deadline)?;
        PngDecoder::with_limits(Cursor::new(clean.as_slice()), limits()).map_err(codec)?
    };
    let frames = animation(
        decoder.apng().map_err(codec)?.into_frames(),
        width,
        height,
        frame_count,
        extra,
        deadline,
    )?;
    let mut encoder = png::Encoder::new(out, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder
        .set_animated(frames.len() as u32, 0)
        .map_err(|_| ImageError::Invalid)?;
    encoder
        .set_blend_op(png::BlendOp::Source)
        .map_err(|_| ImageError::Invalid)?;
    let mut writer = encoder.write_header().map_err(|_| ImageError::Invalid)?;
    for frame in frames {
        check_time(deadline)?;
        writer
            .set_frame_delay(delay(&frame) as u16, 1000)
            .map_err(|_| ImageError::Invalid)?;
        writer
            .write_image_data(frame.buffer().as_raw())
            .map_err(|_| ImageError::Invalid)?;
    }
    writer.finish().map_err(|_| ImageError::Invalid)
}

fn jpeg_derivative(source: &[u8], out: &mut Output, deadline: Instant) -> Result<(), ImageError> {
    use zune_core::{colorspace::ColorSpace, options::DecoderOptions};
    // The strict decoder requires complete entropy, and rejects truncated scans.
    if !source.starts_with(b"\xff\xd8") || !source.windows(2).any(|marker| marker == b"\xff\xd9") {
        return Err(ImageError::Invalid);
    }
    let options = DecoderOptions::default()
        .set_strict_mode(true)
        .set_max_width(MAX_DIMENSION as usize)
        .set_max_height(MAX_DIMENSION as usize)
        .jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(
        zune_core::bytestream::ZCursor::new(source),
        options,
    );
    decoder.decode_headers().map_err(|_| ImageError::Invalid)?;
    let (width, height) = decoder.dimensions().ok_or(ImageError::Invalid)?;
    let count = pixels(width as u32, height as u32)?;
    check_time(deadline)?;
    let rgb = decoder.decode().map_err(|_| ImageError::Invalid)?;
    check_time(deadline)?;
    if rgb.len() as u64 != count * 3 {
        return Err(ImageError::Invalid);
    }
    JpegEncoder::new_with_quality(out, 90)
        .encode(&rgb, width as u32, height as u32, ExtendedColorType::Rgb8)
        .map_err(codec)
}

fn gif_derivative(source: &[u8], out: &mut Output, deadline: Instant) -> Result<(), ImageError> {
    // Strict LZW end-code and frame geometry verification, before the compositing decoder.
    let mut options = gif::DecodeOptions::new();
    options.check_frame_consistency(true);
    options.check_lzw_end_code(true);
    let mut strict = options
        .read_info(Cursor::new(source))
        .map_err(|_| ImageError::Invalid)?;
    let (width, height) = (u32::from(strict.width()), u32::from(strict.height()));
    let per_frame = pixels(width, height)?;
    let mut count = 0;
    let mut buffer = Vec::new();
    while strict
        .next_frame_info()
        .map_err(|_| ImageError::Invalid)?
        .is_some()
    {
        check_time(deadline)?;
        count += 1;
        if count > MAX_FRAMES || per_frame * count as u64 > MAX_PIXELS {
            return Err(ImageError::Limit);
        }
        buffer.resize(strict.buffer_size(), 0);
        strict
            .read_into_buffer(&mut buffer)
            .map_err(|_| ImageError::Invalid)?;
    }
    if count == 0 {
        return Err(ImageError::Invalid);
    }
    drop(strict);
    let mut decoder = GifDecoder::new(Cursor::new(source)).map_err(codec)?;
    decoder.set_limits(limits()).map_err(codec)?;
    let frames = animation(decoder.into_frames(), width, height, count, 0, deadline)?;
    let mut encoder = GifEncoder::new_with_speed(out, 10);
    if count > 1 {
        encoder
            .set_repeat(image::codecs::gif::Repeat::Infinite)
            .map_err(codec)?;
    }
    for frame in frames {
        check_time(deadline)?;
        let timing = image::Delay::from_numer_denom_ms(delay(&frame), 1);
        encoder
            .encode_frame(Frame::from_parts(frame.into_buffer(), 0, 0, timing))
            .map_err(codec)?;
    }
    Ok(())
}

// RIFF's chunk boundaries establish the exact frame count before the pixel decoder allocates
// a frame. Ignore trailing bytes outside the declared container, but refuse truncated chunks.
fn webp_frames(source: &[u8], deadline: Instant) -> Result<(&[u8], usize), ImageError> {
    if source.get(..4) != Some(b"RIFF") || source.get(8..12) != Some(b"WEBP") {
        return Err(ImageError::Invalid);
    }
    let size =
        u32::from_le_bytes(source[4..8].try_into().map_err(|_| ImageError::Invalid)?) as usize;
    let source = source
        .get(..size.checked_add(8).ok_or(ImageError::Invalid)?)
        .ok_or(ImageError::Invalid)?;
    let mut chunks = source.get(12..).ok_or(ImageError::Invalid)?;
    let mut found = 0;
    while !chunks.is_empty() {
        check_time(deadline)?;
        let header = chunks.get(..8).ok_or(ImageError::Invalid)?;
        let size =
            u32::from_le_bytes(header[4..8].try_into().map_err(|_| ImageError::Invalid)?) as usize;
        if &header[..4] == b"ANMF" {
            found += 1;
            if found > MAX_FRAMES {
                return Err(ImageError::Limit);
            }
        }
        let length = 8usize
            .checked_add(size)
            .and_then(|n| n.checked_add(size % 2))
            .ok_or(ImageError::Invalid)?;
        chunks = chunks.get(length..).ok_or(ImageError::Invalid)?;
    }
    Ok((source, found))
}

fn webp_derivative(source: &[u8], out: &mut Output, deadline: Instant) -> Result<(), ImageError> {
    let (source, frame_count) = webp_frames(source, deadline)?;
    let mut decoder = WebPDecoder::new(Cursor::new(source)).map_err(codec)?;
    let (width, height) = decoder.dimensions();
    pixels(width, height)?;
    decoder.set_limits(limits()).map_err(codec)?;
    if decoder.has_animation() {
        let frames = animation(
            decoder.into_frames(),
            width,
            height,
            frame_count,
            0,
            deadline,
        )?;
        return webp_animation(frames, width, height, out, deadline);
    }
    if frame_count != 0 {
        return Err(ImageError::Invalid);
    }
    let rgba = image(decoder, deadline)?;
    WebPEncoder::new_lossless(out)
        .encode(rgba.as_raw(), width, height, ExtendedColorType::Rgba8)
        .map_err(codec)
}

// Write an animated WebP from complete, independently encoded full-canvas VP8L frames.
// No caller-provided chunks, offsets, blending flags, metadata or RIFF lengths survive.
fn webp_animation(
    frames: Vec<Frame>,
    width: u32,
    height: u32,
    out: &mut Output,
    deadline: Instant,
) -> Result<(), ImageError> {
    fn u24(value: u32) -> [u8; 3] {
        let [a, b, c, _] = value.to_le_bytes();
        [a, b, c]
    }
    fn write(out: &mut Output, data: &[u8]) -> Result<(), ImageError> {
        out.write_all(data).map_err(|_| ImageError::Limit)
    }
    write(out, b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\x12\0\0\0")?;
    write(out, &u24(width - 1))?;
    write(out, &u24(height - 1))?;
    write(out, b"ANIM\x06\0\0\0\0\0\0\0\0\0")?;
    for frame in frames {
        check_time(deadline)?;
        let mut encoded = Output::new(out.maximum.saturating_sub(out.bytes.len()), deadline);
        let result = WebPEncoder::new_lossless(&mut encoded)
            .encode(
                frame.buffer().as_raw(),
                width,
                height,
                ExtendedColorType::Rgba8,
            )
            .map_err(codec);
        let encoded = encoded.finish(result)?;
        // The encoder emits the simple lossless image container. The generated VP8L chunk
        // starts after the 12-byte RIFF header and includes its own even-byte padding.
        if encoded.get(..4) != Some(b"RIFF") || encoded.get(8..16) != Some(b"WEBPVP8L") {
            return Err(ImageError::Invalid);
        }
        let chunk = encoded.get(12..).ok_or(ImageError::Invalid)?;
        let size = u32::try_from(16 + chunk.len()).map_err(|_| ImageError::Limit)?;
        write(out, b"ANMF")?;
        write(out, &size.to_le_bytes())?;
        write(out, &[0; 6])?;
        write(out, &u24(width - 1))?;
        write(out, &u24(height - 1))?;
        write(out, &u24(delay(&frame)))?;
        write(out, &[2])?;
        write(out, chunk)?;
    }
    let size = u32::try_from(out.bytes.len().checked_sub(8).ok_or(ImageError::Invalid)?)
        .map_err(|_| ImageError::Limit)?;
    out.bytes[4..8].copy_from_slice(&size.to_le_bytes());
    Ok(())
}

fn derive_sync(
    source: &[u8],
    content_type: &str,
    maximum: usize,
    deadline: Instant,
) -> Result<Derivative, ImageError> {
    let maximum = maximum.min(MAX_OBJECT_BYTES);
    if source.is_empty() || source.len() > maximum || maximum == 0 {
        return Err(ImageError::Limit);
    }
    check_time(deadline)?;
    let mut out = Output::new(maximum, deadline);
    let (content_type, result) = match content_type {
        "image/png" => ("image/png", png_derivative(source, &mut out, deadline)),
        "image/jpeg" => ("image/jpeg", jpeg_derivative(source, &mut out, deadline)),
        "image/gif" => ("image/gif", gif_derivative(source, &mut out, deadline)),
        "image/webp" => ("image/webp", webp_derivative(source, &mut out, deadline)),
        _ => return Err(ImageError::Invalid),
    };
    Ok(Derivative {
        content_type,
        bytes: out.finish(result)?,
    })
}

/// Decode/re-encode one fully verified passive source. Two blocking workers maximum per
/// process; a timed-out worker retains its permit until it actually stops. The encoded input,
/// frame count, total pixel allocations and emitted bytes remain bounded in the worker.
pub async fn derive(
    source: Bytes,
    content_type: String,
    maximum: usize,
    deadline: tokio::time::Instant,
) -> Result<Derivative, ImageError> {
    static WORKERS: OnceLock<Arc<Semaphore>> = OnceLock::new();
    let workers = WORKERS
        .get_or_init(|| Arc::new(Semaphore::new(MAX_WORKERS)))
        .clone();
    let permit = tokio::time::timeout_at(deadline, workers.acquire_owned())
        .await
        .map_err(|_| ImageError::Deadline)?
        .map_err(|_| ImageError::Deadline)?;
    let worker = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        derive_sync(&source, &content_type, maximum, deadline.into_std())
    });
    tokio::time::timeout_at(deadline, worker)
        .await
        .map_err(|_| ImageError::Deadline)?
        .map_err(|_| ImageError::Invalid)?
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    const LIMIT: usize = 1024 * 1024;
    fn deadline() -> Instant {
        Instant::now() + std::time::Duration::from_secs(5)
    }
    fn rgba() -> RgbaImage {
        RgbaImage::from_pixel(3, 2, image::Rgba([23, 91, 151, 255]))
    }
    fn raw_png() -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, 3, 2);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .add_text_chunk("Comment".into(), "private-location".into())
            .unwrap();
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(rgba().as_raw()).unwrap();
        writer.finish().unwrap();
        bytes
    }

    #[test]
    fn strips_png_text_and_trailing_data_preserving_pixels() {
        let mut source = raw_png();
        source.extend_from_slice(b"private-EXIF-tail");
        let output = derive_sync(&source, "image/png", LIMIT, deadline()).unwrap();
        assert_eq!(output.content_type, "image/png");
        assert!(
            !output
                .bytes
                .windows(16)
                .any(|bytes| bytes == b"private-location")
        );
        assert!(
            !output
                .bytes
                .windows(17)
                .any(|bytes| bytes == b"private-EXIF-tail")
        );
        let image = image::load_from_memory_with_format(&output.bytes, image::ImageFormat::Png)
            .unwrap()
            .to_rgba8();
        assert_eq!(image, rgba());
    }

    #[test]
    fn static_sources_are_reencoded_in_the_admitted_format() {
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, 90)
            .encode(&[127; 18], 3, 2, ExtendedColorType::Rgb8)
            .unwrap();
        let mut gif = Vec::new();
        GifEncoder::new(&mut gif)
            .encode_frame(Frame::new(rgba()))
            .unwrap();
        let mut webp = Vec::new();
        WebPEncoder::new_lossless(&mut webp)
            .encode(rgba().as_raw(), 3, 2, ExtendedColorType::Rgba8)
            .unwrap();
        for (source, mime, format) in [
            (jpeg, "image/jpeg", image::ImageFormat::Jpeg),
            (gif, "image/gif", image::ImageFormat::Gif),
            (webp, "image/webp", image::ImageFormat::WebP),
        ] {
            let output = derive_sync(&source, mime, LIMIT, deadline()).unwrap();
            assert_eq!(output.content_type, mime);
            assert_eq!(
                image::load_from_memory_with_format(&output.bytes, format)
                    .unwrap()
                    .to_rgba8()
                    .dimensions(),
                (3, 2)
            );
        }
    }

    #[test]
    fn animations_round_trip_frame_count_and_safe_delays() {
        let frames = || {
            vec![
                Frame::from_parts(rgba(), 0, 0, image::Delay::from_numer_denom_ms(100, 1)),
                Frame::from_parts(
                    RgbaImage::from_pixel(3, 2, image::Rgba([250, 50, 10, 255])),
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(200, 1),
                ),
            ]
        };
        let mut webp = Output::new(LIMIT, deadline());
        webp_animation(frames(), 3, 2, &mut webp, deadline()).unwrap();
        let source = webp.finish(Ok(())).unwrap();
        let result = derive_sync(&source, "image/webp", LIMIT, deadline()).unwrap();
        let decoded = WebPDecoder::new(Cursor::new(result.bytes))
            .unwrap()
            .into_frames()
            .collect_frames()
            .unwrap();
        assert_eq!(decoded.len(), 2);
        assert_eq!(delay(&decoded[0]), 100);
        assert_eq!(delay(&decoded[1]), 200);
        assert_eq!(decoded[0].buffer(), frames()[0].buffer());
        let mut gif = Vec::new();
        GifEncoder::new(&mut gif).encode_frames(frames()).unwrap();
        let output = derive_sync(&gif, "image/gif", LIMIT, deadline()).unwrap();
        let decoded = GifDecoder::new(Cursor::new(output.bytes))
            .unwrap()
            .into_frames()
            .collect_frames()
            .unwrap();
        assert_eq!(decoded.len(), 2);
        assert_eq!(delay(&decoded[1]), 200);
        let mut apng = Vec::new();
        let mut encoder = png::Encoder::new(&mut apng, 3, 2);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_animated(2, 0).unwrap();
        let mut writer = encoder.write_header().unwrap();
        for frame in frames() {
            writer.set_frame_delay(delay(&frame) as u16, 1000).unwrap();
            writer.write_image_data(frame.buffer().as_raw()).unwrap();
        }
        writer.finish().unwrap();
        let output = derive_sync(&apng, "image/png", LIMIT, deadline()).unwrap();
        let decoded = PngDecoder::new(Cursor::new(output.bytes))
            .unwrap()
            .apng()
            .unwrap()
            .into_frames()
            .collect_frames()
            .unwrap();
        assert_eq!(decoded.len(), 2);
        assert_eq!(delay(&decoded[1]), 200);
    }

    #[test]
    fn strips_metadata_from_jpeg_gif_and_webp() {
        let secret = b"private-gps-comment";
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, 90)
            .encode(&[127; 18], 3, 2, ExtendedColorType::Rgb8)
            .unwrap();
        let mut comment = vec![0xff, 0xfe];
        comment.extend_from_slice(&((secret.len() + 2) as u16).to_be_bytes());
        comment.extend_from_slice(secret);
        jpeg.splice(2..2, comment);
        let mut gif = Vec::new();
        GifEncoder::new(&mut gif)
            .encode_frame(Frame::new(rgba()))
            .unwrap();
        let mut comment = vec![0x21, 0xfe, secret.len() as u8];
        comment.extend_from_slice(secret);
        comment.push(0);
        gif.splice(gif.len() - 1..gif.len() - 1, comment);
        let mut simple = Vec::new();
        WebPEncoder::new_lossless(&mut simple)
            .encode(rgba().as_raw(), 3, 2, ExtendedColorType::Rgba8)
            .unwrap();
        let mut webp = b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0\x04\0\0\0\x02\0\0\x01\0\0".to_vec();
        webp.extend_from_slice(&simple[12..]);
        webp.extend_from_slice(b"XMP ");
        webp.extend_from_slice(&(secret.len() as u32).to_le_bytes());
        webp.extend_from_slice(secret);
        if !secret.len().is_multiple_of(2) {
            webp.push(0);
        }
        let size = (webp.len() - 8) as u32;
        webp[4..8].copy_from_slice(&size.to_le_bytes());
        for (source, mime) in [
            (jpeg, "image/jpeg"),
            (gif, "image/gif"),
            (webp, "image/webp"),
        ] {
            assert!(source.windows(secret.len()).any(|bytes| bytes == secret));
            let output = derive_sync(&source, mime, LIMIT, deadline()).unwrap();
            assert!(
                !output
                    .bytes
                    .windows(secret.len())
                    .any(|bytes| bytes == secret)
            );
        }
    }

    #[test]
    fn rejects_excess_frames_before_compositing() {
        let mut gif = Vec::new();
        let mut encoder = GifEncoder::new(&mut gif);
        for _ in 0..=MAX_FRAMES {
            encoder.encode_frame(Frame::new(rgba())).unwrap();
        }
        drop(encoder);
        assert!(matches!(
            derive_sync(&gif, "image/gif", LIMIT, deadline()),
            Err(ImageError::Limit)
        ));
    }

    #[test]
    fn refuses_wrong_type_truncated_crc_dimensions_and_budget() {
        let source = raw_png();
        assert!(derive_sync(&source, "image/jpeg", LIMIT, deadline()).is_err());
        assert!(derive_sync(&source[..source.len() - 8], "image/png", LIMIT, deadline()).is_err());
        let mut corrupt = source.clone();
        corrupt[29] ^= 1;
        assert!(derive_sync(&corrupt, "image/png", LIMIT, deadline()).is_err());
        assert!(matches!(
            derive_sync(&source, "image/png", source.len() - 1, deadline()),
            Err(ImageError::Limit)
        ));
        assert!(matches!(pixels(8193, 2), Err(ImageError::Limit)));
        assert!(matches!(pixels(8192, 8192), Err(ImageError::Limit)));
        assert!(matches!(
            derive_sync(&source, "image/png", LIMIT, Instant::now()),
            Err(ImageError::Deadline)
        ));
    }
}
