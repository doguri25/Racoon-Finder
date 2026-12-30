#![allow(
    unsafe_code,
    reason = "the workspace's icons, and the picture that one of them gives for a size"
)]

//! The icons of the workspace, which Finder shows.

use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use objc2::rc::autoreleasepool;
use objc2_app_kit::{NSImage, NSWorkspace};
use objc2_core_foundation::CGFloat;
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use objc2_uniform_type_identifiers::{UTType, UTTypeData, UTTypeFolder};

use super::{Icon, IconKind};
use crate::thumbs::{Thumb, drawn};

pub(super) fn kind_icon(kind: &IconKind, size: u32) -> Icon {
    autoreleasepool(|_| {
        let named = match kind {
            IconKind::File(Some(extension)) => {
                UTType::typeWithFilenameExtension(&NSString::from_str(extension))
            }
            _ => None,
        };
        // SAFETY: types of the system's, set once their framework is loaded, which it is.
        let (folder, data) = unsafe { (UTTypeFolder, UTTypeData) };
        let of = match kind {
            IconKind::Folder => folder,
            IconKind::File(_) => named.as_deref().unwrap_or(data),
        };
        picture(&NSWorkspace::sharedWorkspace().iconForContentType(of), size)
    })
}

pub(super) fn item_icon(path: &Path, size: u32) -> Icon {
    let Ok(about) = std::fs::symlink_metadata(path) else {
        return Icon::None;
    };
    // A program without an extension shows as one, which its name does not tell.
    let is_program = path.extension().is_none() && about.permissions().mode() & 0o111 != 0;
    if about.is_file() && !is_program && !has_own(path) {
        return Icon::None;
    }
    let Some(text) = path.to_str() else {
        return Icon::None;
    };
    autoreleasepool(|_| {
        let text = NSString::from_str(text);
        picture(&NSWorkspace::sharedWorkspace().iconForFile(&text), size)
    })
}

/// Any item: Finder lets each have an icon of its own.
pub(super) fn own_icons(_kind: &IconKind) -> bool {
    true
}

/// Whether Finder's note of the file at `path` says that it has an icon of its own, or is an alias.
fn has_own(path: &Path) -> bool {
    /// `kHasCustomIcon` and `kIsAlias`.
    const OWN: u16 = 0x0400 | 0x8000;
    let mut note = [0_u8; 32];
    let read = rustix::fs::lgetxattr(path, "com.apple.FinderInfo", &mut note[..]);
    read.is_ok_and(|read| read >= 10) && u16::from_be_bytes([note[8], note[9]]) & OWN != 0
}

/// `image` as `size` × `size` pixels.
fn picture(image: &NSImage, size: u32) -> Icon {
    let side = CGFloat::from(size);
    let mut room = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(side, side));
    // SAFETY: a live rectangle, no context and no hints. Of its pictures the image takes the one that
    // is best for that many pixels.
    let best = unsafe { image.CGImageForProposedRect_context_hints(&raw mut room, None, None) };
    match best.and_then(|best| drawn(&best, size, size)) {
        Some(rgba) => Icon::Made(Thumb {
            width: size,
            height: size,
            rgba,
        }),
        None => Icon::Failed("the icon gave no picture".to_owned()),
    }
}
