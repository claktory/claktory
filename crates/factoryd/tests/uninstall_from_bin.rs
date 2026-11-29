//! Uninstalling removes the home's programs even when factoryd was started
//! in their folder, as the installer's uninstaller starts it. A process of
//! its own: the test moves its current folder, which is the whole process's.
#![cfg(windows)]

use factoryd::windows::install::remove_folder;

#[test]
fn a_folder_this_process_is_in_is_removed_all_the_same() {
    let root = std::env::temp_dir().join(format!("claktory-uninstall-cwd-{}", std::process::id()));
    let bin = root.join("bin");
    std::fs::create_dir_all(bin.join("helpers")).expect("folders");
    std::fs::write(bin.join("helpers").join("factoryd.exe"), "stand-in").expect("program");
    std::fs::write(root.join("config.json"), "{}").expect("data");
    std::env::set_current_dir(bin.join("helpers")).expect("into the folder");
    remove_folder(&root, &bin).expect("removed");
    assert!(!bin.exists());
    assert!(root.join("config.json").is_file());
    std::env::set_current_dir(std::env::temp_dir()).expect("out");
    let _ = std::fs::remove_dir_all(root);
}
