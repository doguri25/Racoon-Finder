#![allow(
    unsafe_code,
    reason = "Image I/O's source of a picture and the constants that name its options"
)]

//! Image I/O: a source of the bytes and its main picture, which it turns upright and makes smaller
//! itself (`CGImageSourceCreateThumbnailAtIndex` of the picture, with a size of all its pixels when
//! all are wanted). It is drawn into an sRGB bitmap, so its color profile is applied.

use objc2::rc::autoreleasepool;
use objc2_core_foundation::{CFBoolean, CFData, CFDictionary, CFNumber, CFString, CFType};
use objc2_core_graphics::CGImage;
use objc2_image_io::{
    CGImageSource, kCGImagePropertyOrientation, kCGImagePropertyPixelHeight,
    kCGImagePropertyPixelWidth, kCGImageSourceCreateThumbnailFromImageAlways,
    kCGImageSourceCreateThumbnailWithTransform, kCGImageSourceThumbnailMaxPixelSize,
};

use super::{Bounds, Start, SystemPicture, SystemPixels};
use crate::thumbs::drawn;

pub(super) fn read(bytes: &[u8], _start: Start, bounds: Bounds) -> SystemPicture {
    autoreleasepool(|_| match decoded(bytes, bounds) {
        Ok(pixels) => SystemPicture::Made(pixels),
        Err(refused) => refused,
    })
}

fn decoded(bytes: &[u8], bounds: Bounds) -> Result<SystemPixels, SystemPicture> {
    let data = CFData::from_bytes(bytes);
    // SAFETY: live data, which the source keeps, and no options.
    let source = unsafe { CGImageSource::with_data(&data, None) }.ok_or(SystemPicture::NoCodec)?;
    // SAFETY: plain getters of a live source.
    let (kind, count, main) = unsafe {
        (
            source.r#type(),
            source.count(),
            source.primary_image_index(),
        )
    };
    if kind.is_none() {
        return Err(SystemPicture::NoCodec);
    }
    if main >= count {
        return Err(SystemPicture::Broken);
    }
    // SAFETY: an index of the source's, and no options.
    let facts = unsafe { source.properties_at_index(main, None) }.ok_or(SystemPicture::Broken)?;
    // SAFETY: the properties of a picture have strings for keys, and objects for values.
    let facts = unsafe { facts.cast_unchecked::<CFString, CFType>() };
    let number = |key: &CFString| facts.get(key)?.downcast::<CFNumber>().ok()?.as_i64();
    // SAFETY: immutable string constants of Image I/O.
    let (width, height, turn) = unsafe {
        (
            number(kCGImagePropertyPixelWidth),
            number(kCGImagePropertyPixelHeight),
            number(kCGImagePropertyOrientation),
        )
    };
    let side = |side: Option<i64>| {
        side.and_then(|side| u32::try_from(side).ok())
            .filter(|side| *side > 0)
            .ok_or(SystemPicture::Broken)
    };
    let (width, height) = (side(width)?, side(height)?);
    if !bounds.hold(width, height) {
        return Err(SystemPicture::TooLarge);
    }
    let (shown_width, shown_height) = bounds.size(width, height);
    let longest = CFNumber::new_i64(i64::from(shown_width.max(shown_height)));
    let yes = CFBoolean::new(true);
    // SAFETY: immutable string constants of Image I/O.
    let keys = unsafe {
        [
            kCGImageSourceCreateThumbnailFromImageAlways,
            kCGImageSourceCreateThumbnailWithTransform,
            kCGImageSourceThumbnailMaxPixelSize,
        ]
    };
    let values: [&CFType; 3] = [yes, yes, &longest];
    let options = CFDictionary::<CFString, CFType>::from_slices(&keys, &values);
    // SAFETY: an index of the source's, and options of the types their keys ask for.
    let image = unsafe { source.thumbnail_at_index(main, Some(options.as_opaque())) }
        .ok_or(SystemPicture::Broken)?;
    let size = |side: usize| u32::try_from(side).map_err(|_| SystemPicture::TooLarge);
    let (made_width, made_height) = (
        size(CGImage::width(Some(&image)))?,
        size(CGImage::height(Some(&image)))?,
    );
    if made_width == 0 || made_height == 0 {
        return Err(SystemPicture::Broken);
    }
    if !bounds.hold(made_width, made_height) {
        return Err(SystemPicture::TooLarge);
    }
    let rgba = drawn(&image, made_width, made_height).ok_or(SystemPicture::Broken)?;
    let quarter = turn.is_some_and(|turn| (5..=8).contains(&turn));
    Ok(SystemPixels {
        width: made_width,
        height: made_height,
        rgba,
        whole: if quarter {
            (height, width)
        } else {
            (width, height)
        },
        turn: 1,
    })
}
