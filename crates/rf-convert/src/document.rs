//! Documents of other programs: 한글, Word, `PowerPoint` and Excel files.

use std::io::Write as _;

use rf_vfs::CancelToken;

use crate::text::{Gathered, NoText};
use crate::work::Work;
use crate::{Kind, Made, NotMade, What, pdf, whole};

mod closed;
#[cfg(test)]
#[path = "../tests/small/files.rs"]
pub(crate) mod files;
mod fonts;
mod hangul;
mod office;
mod reading;
mod tracked;
mod words;
mod written;

/// The largest file that is read, in bytes.
const LARGEST: u64 = 256 * 1024 * 1024;

/// A document as a PDF file.
#[derive(Debug, PartialEq, Eq)]
struct Drawn {
    pdf: Vec<u8>,
    /// See [`Made::is_partial`].
    is_partial: bool,
}

pub(crate) fn make(work: &mut Work<'_>) -> Result<Vec<Made>, NotMade> {
    let bytes = whole::bytes(work, 0, LARGEST)?;
    let is_hangul = matches!(work.kind, Kind::Hwp | Kind::Hwpx);
    let mut is_partial = false;
    let (end, made) = match work.what {
        What::Pages(format) => {
            let format = *format;
            let drawn = to_pdf(work, &bytes, is_hangul)?;
            drop(bytes);
            let made = pdf::pages(work, drawn.pdf, format)?;
            return Ok(marked(made, drawn.is_partial));
        }
        What::Pdf => {
            let drawn = to_pdf(work, &bytes, is_hangul)?;
            is_partial = drawn.is_partial;
            (".pdf", drawn.pdf)
        }
        What::Hwp if is_hangul => (".hwp", hangul::to_hwp(&bytes, work.passwords)?),
        What::Hwpx if is_hangul => (".hwpx", hangul::to_hwpx(&bytes, work.passwords)?),
        What::Text if is_hangul => (
            ".txt",
            hangul::to_text(&bytes, work.passwords, work.cancel)?,
        ),
        _ => return Err(NotMade::Nothing),
    };
    whole::checkpoint(work)?;
    let name = work.named(end);
    let made = whole::one(work, name, |file| Ok(file.write_all(&made)?))?;
    (work.tell)(1.0);
    Ok(marked(made, is_partial))
}

/// Keeps what is written in the 한글 document in `bytes`; with `pages`, by its pages, which are laid out for
/// that.
pub(crate) fn words_of_hangul(
    bytes: &[u8],
    pages: bool,
    gathered: &mut Gathered,
    cancel: &CancelToken,
) -> Result<(), NoText> {
    reading::words(bytes, pages, gathered, cancel)
}

fn marked(mut made: Vec<Made>, is_partial: bool) -> Vec<Made> {
    for made in &mut made {
        made.is_partial = is_partial;
    }
    made
}

fn to_pdf(work: &mut Work<'_>, bytes: &[u8], is_hangul: bool) -> Result<Drawn, NotMade> {
    let made = if is_hangul {
        hangul::to_pdf(bytes, work.passwords, work.cancel, work.tell)
    } else {
        office::to_pdf(bytes, work.cancel, work.tell)
    }?;
    whole::checkpoint(work)?;
    Ok(made)
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::fs;

    use tempfile::TempDir;

    use super::*;
    use crate::work::STILL;
    use crate::{Password, PictureFormat};

    /// What comes of `bytes` in a file called `name`, and the bytes of the first file made.
    fn made(
        name: &str,
        bytes: &[u8],
        kind: Kind,
        what: &What,
        password: Option<&str>,
    ) -> Result<(Vec<Made>, Vec<u8>), NotMade> {
        let folder = TempDir::new().expect("a folder");
        let source = folder.path().join(name);
        fs::write(&source, bytes).expect("written");
        let into = folder.path().join("into");
        fs::create_dir(&into).expect("a folder");
        let password: Vec<Password> = password
            .map(|it| Password::new(it.to_owned()))
            .into_iter()
            .collect();
        let mut told = Vec::new();
        let made = make(&mut Work {
            what,
            kind,
            sources: &[source],
            passwords: &password,
            into: &into,
            tell: &mut |done| told.push(done),
            cancel: &CancelToken::new(),
        });
        match made {
            Ok(made) => {
                assert_eq!(told.last(), Some(&1.0));
                told.retain(|done| *done > STILL);
                assert!(told.is_sorted(), "{told:?}");
                let bytes = fs::read(&made[0].path).expect("read");
                Ok((made, bytes))
            }
            Err(why) => {
                assert_eq!(fs::read_dir(&into).expect("a folder").count(), 0);
                Err(why)
            }
        }
    }

    #[test]
    fn a_document_becomes_a_pdf_beside_it() {
        let source = files::hwp(&["Hello"], None);
        let (files, bytes) = made("a.b.hwp", &source, Kind::Hwp, &What::Pdf, None).expect("made");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, OsStr::new("a.b.pdf"));
        assert!(bytes.starts_with(b"%PDF-"));
        let source = files::docx("Hello");
        let (files, bytes) = made("a.docx", &source, Kind::Office, &What::Pdf, None).expect("made");
        assert_eq!(files[0].name, OsStr::new("a.pdf"));
        assert!(bytes.starts_with(b"%PDF-"));
    }

    #[test]
    fn each_of_the_two_kinds_of_hangul_becomes_the_other() {
        let hwp = files::hwp(&["가나다"], None);
        let (files, hwpx) = made("a.hwp", &hwp, Kind::Hwp, &What::Hwpx, None).expect("made");
        assert_eq!(files[0].name, OsStr::new("a.hwpx"));
        let (files, _) = made("a.hwpx", &hwpx, Kind::Hwpx, &What::Hwp, None).expect("made");
        assert_eq!(files[0].name, OsStr::new("a.hwp"));
        let text = made("a.hwpx", &hwpx, Kind::Hwpx, &What::Text, None)
            .expect("made")
            .1;
        assert_eq!(String::from_utf8(text).expect("text").trim(), "가나다");
    }

    #[test]
    fn a_locked_document_opens_with_its_password_only() {
        let locked = files::hwp(&["비밀"], Some("열려라"));
        let text = |password| made("a.hwp", &locked, Kind::Hwp, &What::Text, password);
        assert_eq!(text(None), Err(NotMade::Password));
        assert_eq!(text(Some("닫혀라")), Err(NotMade::Password));
        let text = String::from_utf8(text(Some("열려라")).expect("opened").1).expect("text");
        assert_eq!(text.trim(), "비밀");
        let mut locked = b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1".to_vec();
        locked.resize(2048, 0);
        locked.extend("EncryptedPackage".encode_utf16().flat_map(u16::to_le_bytes));
        let made = made("a.docx", &locked, Kind::Office, &What::Pdf, None);
        assert_eq!(made, Err(NotMade::Locked));
    }

    #[test]
    fn what_is_damaged_or_not_to_be_had_leaves_nothing() {
        let kinds = [
            ("a.hwp", Kind::Hwp),
            ("a.hwpx", Kind::Hwpx),
            ("a.docx", Kind::Office),
            ("a.xlsx", Kind::Workbook),
        ];
        let mut cut = files::docx("Hello");
        cut.truncate(cut.len() / 2);
        let mut half = files::hwp(&["안녕"], None);
        half.truncate(half.len() / 2);
        for (name, kind) in kinds {
            for bytes in [&b""[..], b"rubbish", b"PK\x03\x04", &cut, &half] {
                let made = made(name, bytes, kind, &What::Pdf, None);
                assert_eq!(made, Err(NotMade::Broken), "{name}, {} bytes", bytes.len());
            }
        }
        let docx = files::docx("Hello");
        let made = made("a.docx", &docx, Kind::Office, &What::Hwp, None);
        assert_eq!(made, Err(NotMade::Nothing));
    }

    #[test]
    fn a_cancelled_one_makes_nothing() {
        let folder = TempDir::new().expect("a folder");
        let source = folder.path().join("a.hwp");
        fs::write(&source, files::hwp(&["가"], None)).expect("written");
        let cancel = CancelToken::new();
        cancel.cancel();
        let made = make(&mut Work {
            what: &What::Pages(PictureFormat::Png),
            kind: Kind::Hwp,
            sources: &[source],
            passwords: &[],
            into: folder.path(),
            tell: &mut |_| {},
            cancel: &cancel,
        });
        assert_eq!(made, Err(NotMade::Cancelled));
        assert_eq!(fs::read_dir(folder.path()).expect("a folder").count(), 1);
    }
}
