mod common;

use lyra_music_lib::scanner::folder_scanner;

#[test]
fn test_scan_empty_folder() {
    let dir = tempfile::tempdir().expect("failed to create temp dir");
    let result = folder_scanner::scan_folder(dir.path().to_str().unwrap()).unwrap();
    assert!(result.is_empty());
}

#[test]
fn test_scan_folder_with_audio_files() {
    let dir = tempfile::tempdir().expect("failed to create temp dir");

    // Create a real WAV file
    common::create_test_wav(dir.path(), "song.wav");

    // Create dummy files with supported extensions
    std::fs::write(dir.path().join("track.mp3"), b"fake mp3").unwrap();
    std::fs::write(dir.path().join("track.flac"), b"fake flac").unwrap();
    std::fs::write(dir.path().join("track.ogg"), b"fake ogg").unwrap();

    let result = folder_scanner::scan_folder(dir.path().to_str().unwrap()).unwrap();
    assert_eq!(result.len(), 4);
}

#[test]
fn test_scan_folder_filters_non_audio() {
    let dir = tempfile::tempdir().expect("failed to create temp dir");

    // Audio files
    std::fs::write(dir.path().join("song.mp3"), b"fake mp3").unwrap();

    // Non-audio files
    std::fs::write(dir.path().join("readme.txt"), b"text").unwrap();
    std::fs::write(dir.path().join("image.png"), b"image").unwrap();
    std::fs::write(dir.path().join("doc.pdf"), b"pdf").unwrap();

    let result = folder_scanner::scan_folder(dir.path().to_str().unwrap()).unwrap();
    assert_eq!(result.len(), 1);
    assert!(result[0].ends_with("song.mp3"));
}

#[test]
fn test_scan_nonexistent_path() {
    let result = folder_scanner::scan_folder("/nonexistent/path/that/does/not/exist");
    assert!(result.is_err());
}

#[test]
fn test_scan_folder_recursive() {
    let dir = tempfile::tempdir().expect("failed to create temp dir");

    // Create nested directories
    let sub = dir.path().join("subdir");
    std::fs::create_dir(&sub).unwrap();
    let deep = sub.join("deep");
    std::fs::create_dir(&deep).unwrap();

    std::fs::write(dir.path().join("root.mp3"), b"fake").unwrap();
    std::fs::write(sub.join("sub.flac"), b"fake").unwrap();
    std::fs::write(deep.join("deep.wav"), b"fake").unwrap();

    let result = folder_scanner::scan_folder(dir.path().to_str().unwrap()).unwrap();
    assert_eq!(result.len(), 3);
}

#[test]
fn test_scan_case_insensitive_extensions() {
    let dir = tempfile::tempdir().expect("failed to create temp dir");

    std::fs::write(dir.path().join("upper.MP3"), b"fake").unwrap();
    std::fs::write(dir.path().join("mixed.FlaC"), b"fake").unwrap();

    let result = folder_scanner::scan_folder(dir.path().to_str().unwrap()).unwrap();
    assert_eq!(result.len(), 2);
}

/// A library on its own mount point (external drive, /mnt/music) has the
/// trash inside it: `.Trash-<uid>/files/`. Files in there were deleted by
/// the user and must not come back into the library.
#[test]
fn test_scan_folder_skips_trash_directories() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("kept.mp3"), b"x").unwrap();
    for trash in [".Trash-1000", ".Trash"] {
        let files = dir.path().join(trash).join("files");
        std::fs::create_dir_all(&files).unwrap();
        std::fs::write(files.join("deleted.mp3"), b"x").unwrap();
    }
    // Only the trash is skipped, not every hidden folder.
    let hidden = dir.path().join(".hidden");
    std::fs::create_dir(&hidden).unwrap();
    std::fs::write(hidden.join("also_kept.mp3"), b"x").unwrap();

    let mut result = folder_scanner::scan_folder(dir.path().to_str().unwrap()).unwrap();
    result.sort();

    let expected = vec![
        hidden.join("also_kept.mp3").to_str().unwrap().to_string(),
        dir.path().join("kept.mp3").to_str().unwrap().to_string(),
    ];
    assert_eq!(result, expected);
}

#[test]
fn test_is_in_trash() {
    use std::path::Path;
    for inside in [
        "/mnt/music/.Trash-1000/files/a.mp3",
        "/mnt/music/.Trash-1000",
        "/mnt/music/.Trash/1000/files/Album/a.mp3",
        "/home/me/.local/share/Trash/files/a.mp3",
    ] {
        assert!(folder_scanner::is_in_trash(Path::new(inside)), "{inside}");
    }
    for outside in [
        "/mnt/music/a.mp3",
        "/mnt/music/Trash/a.mp3",
        "/mnt/music/.Trashcan/a.mp3",
        "/mnt/music/share/Trash/a.mp3",
        "/mnt/music/White Trash/a.mp3",
    ] {
        assert!(
            !folder_scanner::is_in_trash(Path::new(outside)),
            "{outside}"
        );
    }
}
