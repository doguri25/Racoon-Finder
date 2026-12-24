use super::*;

#[test]
fn too_many_items_are_refused_on_either_side() {
    let root = tempfile::tempdir().unwrap();
    for (folder, files) in [("few", 2), ("many", 4)] {
        std::fs::create_dir(root.path().join(folder)).unwrap();
        for file in 0..files {
            std::fs::write(root.path().join(folder).join(file.to_string()), "").unwrap();
        }
    }
    let path = |name: &str| VPath::local(root.path().join(name)).unwrap();
    for (left, right) in [("few", "many"), ("many", "few")] {
        let ask = Ask {
            left: path(left),
            right: path(right),
            folding: NameFolding::Exact,
            content: false,
        };
        let up_to = |most| {
            let cancel = CancelToken::new();
            compare_up_to(&ask, &Vfs::with_local(), &cancel, &|_| {}, most)
        };
        assert!(matches!(up_to(3), Err(Refused::TooMany)));
        assert_eq!(up_to(4).unwrap().rows.len(), 4);
    }
}
