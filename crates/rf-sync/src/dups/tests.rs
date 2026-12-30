use super::*;

#[test]
fn too_many_items_in_all_the_folders_are_refused() {
    let root = tempfile::tempdir().unwrap();
    for folder in ["a", "b"] {
        std::fs::create_dir(root.path().join(folder)).unwrap();
        for file in 0..3 {
            std::fs::write(root.path().join(folder).join(file.to_string()), folder).unwrap();
        }
    }
    let path = |name: &str| VPath::local(root.path().join(name)).unwrap();
    let ask = Ask {
        folders: vec![path("a"), path("b")],
        by: By::Content,
        least: 1,
        never: Vec::new(),
        system: Vec::new(),
        everything: false,
    };
    let up_to = |most| {
        let vfs = Vfs::with_local();
        find_up_to(&ask, &vfs, &CancelToken::new(), &|_| {}, most)
    };
    assert!(matches!(up_to(5), Err(Refused::TooMany)));
    assert_eq!(up_to(6).unwrap().files, 6);
}
