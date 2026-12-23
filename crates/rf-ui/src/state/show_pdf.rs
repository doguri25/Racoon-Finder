//! What the PDF viewer opens with (VIEW-05). Which viewer suits an item is [`super::show_text`]'s
//! to say.

use rf_core::{Entry, EntryKind, VPath};

use super::{AppState, Effect};
use crate::format;
use crate::settings::PdfSettings;

impl AppState {
    /// How the PDF viewer shows a file: what was chosen there last.
    pub fn pdf_settings(&self) -> PdfSettings {
        self.viewers.2
    }

    pub fn set_pdf_settings(&mut self, settings: PdfSettings) {
        self.viewers.2 = settings;
    }

    pub(super) fn show_pdf(&mut self, path: VPath) -> Vec<Effect> {
        self.close_quick_look();
        self.archives.pdf_from = Some(path.clone());
        vec![Effect::ShowPdf(path)]
    }

    /// The PDF viewer closed: the archive its file may be in is not in use for it any more.
    pub fn pdf_closed(&mut self) {
        self.archives.pdf_from = None;
    }

    /// Whether the item menu offers PDF 뷰어로 보기 for `items`: one PDF file.
    pub(super) fn has_pdf(items: &[(VPath, &Entry)]) -> bool {
        matches!(items, [(_, entry)] if entry.kind == EntryKind::File && format::is_pdf(entry))
    }
}
