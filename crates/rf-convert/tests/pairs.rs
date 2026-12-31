//! Each kind of file is made into all that its menu says, and what comes of it is read back.

mod small;

#[test]
fn pictures_become_all_that_they_can() {
    small::pictures();
}

#[test]
fn drawings_become_all_that_they_can() {
    small::drawings();
}

#[test]
fn pdf_files_become_all_that_they_can() {
    small::pdf_files();
}

#[test]
fn the_pdf_file_that_is_to_blame_tells_why() {
    small::pdf_files_that_are_not_merged();
}

#[test]
fn hangul_documents_become_all_that_they_can() {
    small::hangul_documents();
}

#[test]
fn office_documents_become_all_that_they_can() {
    small::office_documents();
}

#[test]
fn tables_become_all_that_they_can() {
    small::tables();
}

#[test]
fn archives_are_left_to_the_jobs() {
    small::archives();
}

#[cfg(unix)]
#[test]
fn songs_and_videos_become_all_that_they_can() {
    small::songs_and_videos("songs_and_videos_become_all_that_they_can");
}
