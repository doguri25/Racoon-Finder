//! 한글 documents, HWP and HWPX, which `rhwp` reads, draws and writes.
//!
//! It draws with the fonts of this computer, and asks no network for others: that is a feature of it
//! that is left out. Pictures that a document only names, by their place on a disk, are not looked for:
//! `rhwp` itself does not, and what it draws with is kept from it ([`closed`]).

use rf_preview::guarded;
use rf_vfs::CancelToken;
use rhwp::DocumentCore;
use rhwp::model::style::SubstFont;
use rhwp::paint::RenderProfile;
use rhwp::renderer::font_environment::FontEnvironment;
use rhwp::renderer::pdf::PdfExportOptions;
use rhwp::service::{DocumentService, OpenOptions, ServiceError};

use super::fonts::{self, Fonts, HANGUL};
use super::words::Words;
use super::{Drawn, closed};
use crate::work::{self, share};
use crate::{NotMade, Password};

pub(super) fn to_pdf(
    bytes: &[u8],
    passwords: &[Password],
    cancel: &CancelToken,
    tell: &mut dyn FnMut(f32),
) -> Result<Drawn, NotMade> {
    let mut document = open(bytes, passwords)?;
    guarded(|| closed::close(document.document_mut())).ok_or(NotMade::Broken)?;
    tell(0.2);
    if cancel.is_cancelled() {
        return Err(NotMade::Cancelled);
    }
    let (found, letter) = found_for(&document)?;
    worked(|| {
        put_in_place(&mut document, &found, letter);
        // Lines break where the fonts that are here in place of its own have them break.
        let fonts = FontEnvironment::from_native_document_substitutions(
            &document.document().doc_info,
            &[],
        )?;
        document.set_font_environment(fonts)
    })?;
    tell(0.4);
    if cancel.is_cancelled() {
        return Err(NotMade::Cancelled);
    }
    let pages: Vec<u32> = (0..document.page_count()).collect();
    if pages.is_empty() {
        return Err(NotMade::Nothing);
    }
    let options = PdfExportOptions {
        fallback_serif: found.serif,
        fallback_sans: found.plain,
        fallback_mono: found.fixed,
        ..PdfExportOptions::default()
    };
    for (index, page) in pages.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(NotMade::Cancelled);
        }
        let profile = RenderProfile::Print;
        let drawn = worked(|| document.render_page_svg_layer_with_profile_native(*page, profile))?;
        if !closed::is_closed(&drawn) {
            return Err(NotMade::Broken);
        }
        tell(0.4 + 0.2 * share(index + 1, pages.len()));
    }
    let made = worked(|| {
        document.render_pages_pdf_native_with_report(&pages, RenderProfile::Print, &options)
    })?;
    tell(0.9);
    // It leaves out a page that it fails on, and says so only here.
    if made.pages.len() == pages.len() && made.pages.iter().all(|it| it.output_index.is_some()) {
        Ok(Drawn {
            pdf: made.bytes,
            is_partial: false,
        })
    } else {
        Err(NotMade::Broken)
    }
}

/// The fonts of this computer that it can be drawn with, and a letter that they have.
fn found_for(document: &DocumentCore) -> Result<(Fonts, char), NotMade> {
    if let Some(found) = fonts::that_have(HANGUL) {
        return Ok((found, HANGUL));
    }
    for page in 0..document.page_count() {
        let text = worked(|| document.extract_page_text_native(page))?;
        if text.chars().any(fonts::is_hangul) {
            return Err(NotMade::NoFont);
        }
    }
    let found = fonts::that_have('A').ok_or(NotMade::NoFont)?;
    Ok((found, 'A'))
}

/// Names one of `found` for each font of the document that is not here, as the document may do itself.
fn put_in_place(document: &mut DocumentCore, found: &Fonts, letter: char) {
    let fonts = &mut document.document_mut().doc_info.font_faces;
    for font in fonts.iter_mut().flatten().filter(|font| !font.is_embedded) {
        let own = font.subst_font.as_ref();
        if own.is_some_and(|it| it.is_embedded || fonts::is_here(&it.face)) {
            continue;
        }
        if let Some(face) = fonts::in_place_of(&font.name, found, letter) {
            font.subst_font = Some(SubstFont {
                face: face.to_owned(),
                font_type: 1,
                ..SubstFont::default()
            });
        }
    }
}

pub(super) fn to_hwp(bytes: &[u8], passwords: &[Password]) -> Result<Vec<u8>, NotMade> {
    let document = open(bytes, passwords)?;
    readable(worked(|| document.export_hwp_with_adapter())?)
}

pub(super) fn to_hwpx(bytes: &[u8], passwords: &[Password]) -> Result<Vec<u8>, NotMade> {
    let document = open(bytes, passwords)?;
    readable(worked(|| document.export_hwpx_native())?)
}

/// What is written in the document, page after page, but for what is at the top and foot of each.
pub(super) fn to_text(
    bytes: &[u8],
    passwords: &[Password],
    cancel: &CancelToken,
) -> Result<Vec<u8>, NotMade> {
    let document = open(bytes, passwords)?;
    let mut words = Words::default();
    for page in 0..document.page_count() {
        if cancel.is_cancelled() {
            return Err(NotMade::Cancelled);
        }
        words.page(&worked(|| document.build_page_render_tree(page))?.root);
    }
    let text = words.finish();
    if text.trim().is_empty() {
        return Err(NotMade::Nothing);
    }
    Ok(text.into_bytes())
}

pub(super) fn open(bytes: &[u8], passwords: &[Password]) -> Result<DocumentCore, NotMade> {
    work::opened(passwords, |password| open_with(bytes, password))
}

fn open_with(bytes: &[u8], password: Option<&Password>) -> Result<DocumentCore, NotMade> {
    let mut options = OpenOptions::new();
    if let Some(password) = password {
        options = options.with_password(password.text());
    }
    let service = DocumentService::new().with_title_scan(false);
    match guarded(|| service.open_bytes(bytes, &options)) {
        Some(Ok(opened)) => Ok(opened.into_core()),
        Some(Err(ServiceError::PasswordRequired | ServiceError::PasswordMismatch)) => {
            Err(NotMade::Password)
        }
        Some(Err(ServiceError::TooLarge { .. })) => Err(NotMade::TooLarge),
        _ => Err(NotMade::Broken),
    }
}

/// `made`, when it opens again: one that nobody can read is not given to anybody.
fn readable(made: Vec<u8>) -> Result<Vec<u8>, NotMade> {
    open(&made, &[]).map(|_| made)
}

/// What `work` gives. The reason of an error is for those who write the library.
pub(super) fn worked<T, E>(work: impl FnOnce() -> Result<T, E>) -> Result<T, NotMade> {
    guarded(work).and_then(Result::ok).ok_or(NotMade::Broken)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;

    use super::super::files::{hwp, hwpx_with};
    use super::*;

    #[test]
    fn every_page_is_drawn() {
        let mut told = Vec::new();
        let tell = &mut |done| told.push(done);
        let made = to_pdf(
            &hwp(&["one", "two", "three"], None),
            &[],
            &CancelToken::new(),
            tell,
        );
        let made = made.expect("made").pdf;
        let document = rf_preview::pdf::read(Arc::new(made), None).expect("a PDF");
        assert_eq!(document.pages().len(), 3);
        // A4, as the empty document is.
        let page = document.pages()[0];
        assert!(
            (page.width - 595.0).abs() < 2.0 && (page.height - 842.0).abs() < 2.0,
            "{page:?}"
        );
        let mut painter = document.painter();
        let picture = painter.page(0, 1.0, None).expect("drawn");
        assert!(
            picture.rgba.as_chunks::<4>().0.iter().any(|it| it[0] < 100),
            "nothing is on it"
        );
        assert!(told.len() >= 3);
    }

    /// Whether the first page of what becomes of `bytes` has blue on it, and red.
    fn blue_and_red(bytes: &[u8]) -> (bool, bool) {
        let made = to_pdf(bytes, &[], &CancelToken::new(), &mut |_| {}).expect("made");
        let document = rf_preview::pdf::read(Arc::new(made.pdf), None).expect("a PDF");
        let picture = document.painter().page(0, 1.0, None).expect("drawn");
        let pixels = picture.rgba.as_chunks::<4>().0;
        let has = |color: [u8; 3]| {
            let mut pixels = pixels.iter();
            pixels.any(|it| it.iter().zip(color).all(|(it, of)| it.abs_diff(of) < 40))
        };
        (has([0, 0, 255]), has([255, 0, 0]))
    }

    #[test]
    fn a_picture_shows_nothing_of_a_file_that_it_names() {
        let folder = tempfile::tempdir().expect("a folder");
        let outside = folder.path().join("outside.png");
        let red = image::RgbImage::from_pixel(8, 8, [255, 0, 0].into());
        red.save(&outside).expect("saved");
        let bytes = fs::read(&outside).expect("read");
        let inside: String = bytes
            .iter()
            .flat_map(|it| ['%'.to_string(), format!("{it:02x}")])
            .collect();

        let picture = |href: &str| {
            format!(
                "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:l=\"http://www.w3.org/1999/xlink\" \
                 width=\"200\" height=\"200\"><rect width=\"200\" height=\"100\" fill=\"#00f\"/>\
                 <image y=\"100\" width=\"200\" height=\"100\" preserveAspectRatio=\"none\" \
                 l:href=\"{href}\"/></svg>"
            )
        };
        let seen = |href: &str| blue_and_red(&hwpx_with(&picture(href), "svg"));
        assert_eq!(seen(&format!("data:image/png,{inside}")), (true, true));
        let absolute = outside.to_str().expect("a text").to_owned();
        // As it is seen from where this runs.
        let here = std::env::current_dir().expect("a folder");
        let up = "../".repeat(here.components().count() - 1);
        let relative = format!("{up}{}", absolute.trim_start_matches('/'));
        assert!(cfg!(windows) || std::path::Path::new(&relative).exists());
        for href in [absolute, relative] {
            assert_eq!(seen(&href), (true, false), "{href}");
        }
    }

    #[test]
    fn the_text_of_every_page_is_there() {
        let text = to_text(&hwp(&["하나", "둘"], None), &[], &CancelToken::new()).expect("text");
        let text = String::from_utf8(text).expect("text");
        assert_eq!(
            text.lines().filter(|it| !it.is_empty()).collect::<Vec<_>>(),
            ["하나", "둘"]
        );
        let empty = to_text(&hwp(&[""], None), &[], &CancelToken::new());
        assert_eq!(empty, Err(NotMade::Nothing));
    }
}
