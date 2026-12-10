//! QuickLook thumbnails (`QLThumbnailGenerator`): the same previews Finder
//! shows, for every type that has a QuickLook extension installed.
//!
//! The generator is asynchronous and reports through a completion handler
//! on one of its own queues; the handler encodes the CGImage (PNG or JPEG) right
//! there and hands the bytes to a tokio oneshot. If the awaiting future is
//! dropped, the request is cancelled so QuickLook stops working on it.

use crate::cache::Cached;
use block2::RcBlock;
use cx_core::{CxError, Result};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::AllocAnyThread;
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImageCompressionFactor};
use objc2_core_foundation::{CFRetained, CGSize};
use objc2_core_graphics::CGImage;
use objc2_foundation::{NSDictionary, NSError, NSNumber, NSString, NSURL};
use std::ffi::c_void;
use std::ptr::NonNull;
use objc2_quick_look_thumbnailing::{
    QLThumbnailGenerationRequest, QLThumbnailGenerationRequestRepresentationTypes, QLThumbnailGenerator, QLThumbnailRepresentation,
};
use std::path::Path;
use std::sync::Mutex;
use tokio::sync::oneshot;

pub(crate) async fn thumbnail(path: &Path, size_px: u32, want: super::Want) -> Result<Cached> {
    let Some(path_str) = path.to_str() else {
        return Err(CxError::Unsupported(format!("non-UTF-8 path {}", path.display())));
    };
    let (tx, rx) = oneshot::channel::<Result<Cached>>();
    // Objective-C objects aren't `Send`, so they must not live across the
    // `.await`; only the cancel guard (below) does.
    let mut pending = {
        let url = NSURL::fileURLWithPath(&NSString::from_str(path_str));
        let side = size_px as f64;
        // SAFETY: plain initializer with valid arguments.
        let request = unsafe {
            QLThumbnailGenerationRequest::initWithFileAtURL_size_scale_representationTypes(
                QLThumbnailGenerationRequest::alloc(),
                &url,
                CGSize { width: side, height: side },
                1.0,
                // Real thumbnails only: generic type icons are drawn by the UI.
                // Apps are the exception: their icon is their picture.
                if want == super::Want::Icon {
                    QLThumbnailGenerationRequestRepresentationTypes::Icon
                } else {
                    QLThumbnailGenerationRequestRepresentationTypes::Thumbnail
                },
            )
        };
        let tx = Mutex::new(Some(tx));
        let handler = RcBlock::new(move |rep: *mut QLThumbnailRepresentation, err: *mut NSError| {
            // This runs on a QuickLook queue, called from Objective-C: a panic
            // must not unwind out of here (that aborts the app), so any
            // surprise becomes a plain "no thumbnail".
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                // SAFETY: QuickLook passes either a valid representation or a valid error.
                unsafe { convert(rep, err) }
            }))
            .unwrap_or_else(|_| Err(CxError::Unsupported("QuickLook: unexpected result".into())));
            if let Some(tx) = tx.lock().unwrap_or_else(|p| p.into_inner()).take() {
                let _ = tx.send(result);
            }
        });
        // SAFETY: the generator is thread-safe; QuickLook copies the block.
        let generator = unsafe { QLThumbnailGenerator::sharedGenerator() };
        unsafe { generator.generateBestRepresentationForRequest_completionHandler(&request, &handler) };
        Pending { generator, request, done: false }
    };
    let result = rx.await;
    pending.done = true;
    result.map_err(|_| CxError::Io("QuickLook dropped the request".into()))?
}

/// Cancels an unfinished request when the awaiting future is dropped.
struct Pending {
    generator: Retained<QLThumbnailGenerator>,
    request: Retained<QLThumbnailGenerationRequest>,
    done: bool,
}

// SAFETY: QLThumbnailGenerator is documented as thread-safe, and the request
// is immutable after creation; we only pass it back to `cancelRequest`.
unsafe impl Send for Pending {}

impl Drop for Pending {
    fn drop(&mut self) {
        if !self.done {
            // SAFETY: cancelling a request we submitted to this generator.
            unsafe { self.generator.cancelRequest(&self.request) };
        }
    }
}

unsafe fn convert(rep: *mut QLThumbnailRepresentation, err: *mut NSError) -> Result<Cached> {
    let Some(rep) = rep.as_ref() else {
        let msg = err.as_ref().map(|e| e.localizedDescription().to_string()).unwrap_or_else(|| "no thumbnail".into());
        return Err(CxError::Unsupported(format!("QuickLook: {msg}")));
    };
    encode(&rep.CGImage())
}

/// PNG or JPEG bytes for a CGImage. Opaque pictures (video frames, photos)
/// become JPEG at the quality the in-process thumbnails use: several times
/// smaller than PNG (and than AppKit's default, near-lossless JPEG), so
/// faster to store, load and decode. Anything with an alpha channel (icons,
/// page previews with shadows) stays PNG.
fn encode(cg: &CGImage) -> Result<Cached> {
    let bitmap = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), cg);
    if bitmap.pixelsWide() <= 0 || bitmap.pixelsHigh() <= 0 {
        return Err(CxError::Unsupported("empty image".into()));
    }
    let data = if bitmap.hasAlpha() {
        // SAFETY: an empty property dictionary is valid for every file type.
        unsafe { bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) }.map(|d| (d, "image/png"))
    } else {
        let quality = NSNumber::new_f64(0.85);
        let value: &AnyObject = &quality;
        // SAFETY: NSImageCompressionFactor takes an NSNumber from 0 to 1.
        let props = NSDictionary::from_slices(&[unsafe { NSImageCompressionFactor }], &[value]);
        unsafe { bitmap.representationUsingType_properties(NSBitmapImageFileType::JPEG, &props) }.map(|d| (d, "image/jpeg"))
    };
    let (data, mime) = data.ok_or_else(|| CxError::Io("thumbnail encoding failed".into()))?;
    Ok(Cached { bytes: data.to_vec(), mime, width: bitmap.pixelsWide() as u32, height: bitmap.pixelsHigh() as u32 })
}

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    static kCGImageSourceThumbnailMaxPixelSize: &'static NSString;
    static kCGImageSourceCreateThumbnailFromImageAlways: &'static NSString;
    static kCGImageSourceCreateThumbnailWithTransform: &'static NSString;
    static kCGImageSourceShouldCacheImmediately: &'static NSString;
    static kCGImageSourceShouldCache: &'static NSString;
    fn CGImageSourceCreateWithURL(url: &NSURL, options: Option<&NSDictionary<NSString, NSNumber>>) -> Option<NonNull<c_void>>;
    fn CGImageSourceCreateThumbnailAtIndex(source: NonNull<c_void>, index: usize, options: &NSDictionary<NSString, NSNumber>) -> Option<NonNull<CGImage>>;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: NonNull<c_void>);
}

/// A picture file shrunk by ImageIO (blocking). Much faster than decoding
/// it whole: JPEGs are decoded at 1/2, 1/4 or 1/8 scale straight from the
/// compressed data and HEIC goes through the hardware decoder, so a
/// 24-megapixel photo takes tens of milliseconds instead of hundreds.
/// Turned upright per its EXIF orientation.
pub(crate) fn image_io(path: &Path, size_px: u32) -> Result<Cached> {
    let Some(path_str) = path.to_str() else {
        return Err(CxError::Unsupported(format!("non-UTF-8 path {}", path.display())));
    };
    let url = NSURL::fileURLWithPath(&NSString::from_str(path_str));
    let yes = NSNumber::new_bool(true);
    let no = NSNumber::new_bool(false);
    let side = NSNumber::new_u32(size_px);
    // SAFETY: ImageIO's documented option keys (CFStrings, toll-free
    // bridged), with values of the documented types.
    let (source_opts, thumb_opts) = unsafe {
        (
            NSDictionary::from_slices(&[kCGImageSourceShouldCache], &[&*no]),
            NSDictionary::from_slices(
                &[kCGImageSourceThumbnailMaxPixelSize, kCGImageSourceCreateThumbnailFromImageAlways, kCGImageSourceCreateThumbnailWithTransform, kCGImageSourceShouldCacheImmediately],
                &[&*side, &*yes, &*yes, &*yes],
            ),
        )
    };
    // SAFETY: a valid URL and options; the source is released right after use.
    let source = unsafe { CGImageSourceCreateWithURL(&url, Some(&source_opts)) }.ok_or_else(|| CxError::Unsupported("ImageIO: can't open".into()))?;
    let image = unsafe { CGImageSourceCreateThumbnailAtIndex(source, 0, &thumb_opts) };
    unsafe { CFRelease(source) };
    let image = image.ok_or_else(|| CxError::Unsupported("ImageIO: can't decode".into()))?;
    // SAFETY: a +1 reference from a Create function, released on drop.
    let image = unsafe { CFRetained::from_raw(image) };
    encode(&image)
}
