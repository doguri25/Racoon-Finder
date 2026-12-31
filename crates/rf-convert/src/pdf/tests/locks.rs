//! Passwords put on files and taken off.

use rf_preview::pdf::{NoPdf, read};

use super::*;

/// Why `file` does not open with `key`.
fn refused(file: &[u8], key: Option<&str>) -> Option<NoPdf> {
    read(Arc::new(file.to_vec()), key.map(password).as_ref()).err()
}

#[test]
fn a_locked_file_opens_with_its_password_only() {
    let file = file_of(&["one", "two"]);
    for key in ["a", "비밀 1", "pass word", &"long".repeat(31)] {
        let trial = made(&What::Locked, &[("a.pdf", &file)], Some(key));
        assert_eq!(trial.names(), ["a_locked.pdf"]);
        let locked = trial.only();
        assert_eq!(refused(&locked, None), Some(NoPdf::Locked));
        assert_eq!(refused(&locked, Some("other")), Some(NoPdf::WrongPassword));
        assert_eq!(said(&locked, Some(key)), ["one", "two"]);

        let raw = String::from_utf8_lossy(&locked).into_owned();
        assert!(raw.contains("/V 5") && raw.contains("/R 6"), "AES-256");
        assert!(key.len() < 4 || !raw.contains(key));
    }
}

#[test]
fn no_two_locks_are_the_same() {
    let file = file_of(&["one"]);
    let locked = || made(&What::Locked, &[("a.pdf", &file)], Some("a")).only();
    let of = |file: &[u8]| {
        let options = lopdf::LoadOptions::with_password("a");
        let document = Document::load_mem_with_options(file, options).expect("it opens");
        let state = document.encryption_state.expect("it was locked");
        state.file_encryption_key().to_vec()
    };
    let (one, two) = (of(&locked()), of(&locked()));
    assert_eq!(one.len(), 32);
    assert_ne!(one, two);
}

#[test]
fn a_lock_needs_a_password() {
    let file = file_of(&["one"]);
    let long = "a".repeat(128);
    for key in [None, Some(""), Some(&*long)] {
        let why = ask(&What::Locked, &[("a.pdf", &file)], key).err();
        assert_eq!(why, Some(NotMade::Password));
    }
    // One that is locked already gets no other lock from who cannot open it.
    let why = ask(&What::Locked, &[("a.pdf", RC4)], Some("new")).err();
    assert_eq!(why, Some(NotMade::Password));
    let stronger = made(&What::Locked, &[("a.pdf", RC4)], Some("key1")).only();
    assert!(String::from_utf8_lossy(&stronger).contains("/R 6"));
    assert_eq!(said(&stronger, Some("key1")), ["Locked page"]);
}

#[test]
fn each_lock_comes_off() {
    for (file, key) in [(RC4, "key1"), (AES128, "key1"), (AES256, "열쇠 1")] {
        let trial = made(&What::Unlocked, &[("a.pdf", file)], Some(key));
        assert_eq!(trial.names(), ["a_unlocked.pdf"]);
        let open = trial.only();
        assert_eq!(said(&open, None), ["Locked page"]);
        assert!(!String::from_utf8_lossy(&open).contains("/Encrypt"));
        for wrong in [None, Some("other"), Some("")] {
            let why = ask(&What::Unlocked, &[("a.pdf", file)], wrong).err();
            assert_eq!(why, Some(NotMade::Password), "{wrong:?}");
        }
    }
}

#[test]
fn a_file_that_opens_for_everyone_has_no_password_to_take_off() {
    let file = file_of(&["one"]);
    for key in [None, Some("a")] {
        let why = ask(&What::Unlocked, &[("a.pdf", &file)], key).err();
        assert_eq!(why, Some(NotMade::Nothing));
    }
    // One that is locked against changes alone is opened for them by its owner.
    for key in [None, Some("other")] {
        let why = ask(&What::Unlocked, &[("a.pdf", OWNER)], key).err();
        assert_eq!(why, Some(NotMade::Password));
    }
}

#[test]
fn what_is_made_of_a_locked_file_is_locked_as_it_was() {
    for (file, key) in [(RC4, "key1"), (AES128, "key1"), (AES256, "열쇠 1")] {
        let open = file_of(&["one"]);
        let sources: [(&str, &[u8]); 2] = [("a.pdf", &open), ("b.pdf", file)];
        for what in [What::Pick("1".to_owned()), What::Merged] {
            let sources = if what == What::Merged {
                &sources[..]
            } else {
                &sources[1..]
            };
            assert_eq!(ask(&what, sources, None).err(), Some(NotMade::Password));
            let why = ask(&what, sources, Some("other")).err();
            assert_eq!(why, Some(NotMade::Password));
            let locked = made(&what, sources, Some(key)).only();
            assert_eq!(refused(&locked, None), Some(NoPdf::Locked), "{what:?}");
            let last = said(&locked, Some(key)).pop();
            assert_eq!(last.as_deref(), Some("Locked page"));
        }
    }
    // What anyone may read stays locked against changes.
    let picked = picked(OWNER, "1");
    assert_eq!(said(&picked, None), ["Locked page"]);
    assert!(String::from_utf8_lossy(&picked).contains("/Encrypt"));
}

/// A file with a signature, and what says that it may not be changed.
fn signed() -> Vec<u8> {
    file_with(&["one"], |make, pages| {
        let signature = make.object(
            "<< /Type /Sig /Filter /Adobe.PPKLite /ByteRange [0 9 99 9] /Contents <30820000> \
             /Reference [<< /TransformMethod /DocMDP >>] >>",
        );
        let field = make.object(format!(
            "<< /Subtype /Widget /Rect [9 9 99 29] /P {} 0 R /T (s) /FT /Sig \
             /V {signature} 0 R /Lock << /Type /SigFieldLock /Action /All >> >>",
            pages[0]
        ));
        add(make, pages[0], &format!("/Annots [{field} 0 R]"));
        let _ = write!(
            make.root,
            "/AcroForm << /Fields [{field} 0 R] /SigFlags 3 >> \
             /Perms << /DocMDP {signature} 0 R >>"
        );
    })
}

#[test]
fn a_signature_does_not_outlive_the_file_it_was_of() {
    let open = signed();
    let mut locked = loaded(&open);
    let lock = crate::pdf::lock::Lock::new("a").expect("a lock");
    lock.put(&mut locked).expect("it is locked");
    let mut bytes = Vec::new();
    locked.save_to(&mut bytes).expect("it is written");
    // Long enough for one that is packed to be smaller.
    let mut long = open.clone();
    long.extend([b' '; 3000]);
    for (what, file, key) in [
        (What::Locked, &open, Some("a")),
        (What::Unlocked, &bytes, None),
        (
            What::Smaller {
                at_most: Some(3000),
            },
            &long,
            None,
        ),
    ] {
        let trial = made(&what, &[("a.pdf", file)], Some("a"));
        assert!(trial.made[0].is_partial, "{what:?}");
        let options = key.map(lopdf::LoadOptions::with_password);
        let options = options.unwrap_or_default();
        let made = Document::load_mem_with_options(&trial.only(), options);
        let made = made.expect("it opens");
        let root = made.catalog().expect("a root");
        assert!(!root.has(b"Perms"), "{what:?}");
        let form = dict_of(&made, root.get(b"AcroForm").expect("a form"));
        assert!(!form.has(b"SigFlags"), "{what:?}");
        let field = notes(&made, 0)[0];
        assert!(field.has(b"T") && !field.has(b"V") && !field.has(b"Lock"));
        let signatures = made.objects.values().filter_map(|it| it.as_dict().ok());
        assert_eq!(signatures.filter(|it| it.has(b"ByteRange")).count(), 0);
    }
    // One without any is all there.
    let trial = made(&What::Locked, &[("a.pdf", &file_of(&["one"]))], Some("a"));
    assert!(!trial.made[0].is_partial);
}
