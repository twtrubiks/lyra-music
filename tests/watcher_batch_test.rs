mod common;

use std::sync::{Arc, Mutex};

use lyra_music_lib::scanner::watcher::process_event_batch;
use lyra_music_lib::storage::library_repo;
use notify::EventKind;
use notify::event::{CreateKind, ModifyKind, RemoveKind, RenameMode};

fn create_event(path: &std::path::Path) -> notify::Event {
    notify::Event::new(EventKind::Create(CreateKind::File)).add_path(path.to_path_buf())
}

fn modify_event(path: &std::path::Path) -> notify::Event {
    notify::Event::new(EventKind::Modify(ModifyKind::Any)).add_path(path.to_path_buf())
}

fn remove_event(path: &std::path::Path) -> notify::Event {
    notify::Event::new(EventKind::Remove(RemoveKind::File)).add_path(path.to_path_buf())
}

fn track_id(db: &Arc<Mutex<rusqlite::Connection>>, path: &std::path::Path) -> Option<i64> {
    let conn = db.lock().unwrap();
    library_repo::get_track_id_by_path(&conn, path.to_str().unwrap()).unwrap()
}

#[test]
fn batch_imports_created_files() {
    let music_dir = tempfile::tempdir().unwrap();
    let data_dir = tempfile::tempdir().unwrap();
    let db = Arc::new(Mutex::new(common::create_test_db()));

    let a = common::create_test_wav(music_dir.path(), "a.wav");
    let b = common::create_test_wav(music_dir.path(), "b.wav");

    let (changed, removed) =
        process_event_batch(&[create_event(&a), create_event(&b)], &db, data_dir.path());

    assert!(changed);
    assert!(removed.is_empty());
    assert!(track_id(&db, &a).is_some());
    assert!(track_id(&db, &b).is_some());
}

/// A Modify event (retag) re-imports the file via upsert — the existing row
/// must keep its id and play_count instead of being replaced by a fresh
/// parse that knows nothing about them.
#[test]
fn batch_preserves_play_count_on_metadata_change() {
    let music_dir = tempfile::tempdir().unwrap();
    let data_dir = tempfile::tempdir().unwrap();
    let db = Arc::new(Mutex::new(common::create_test_db()));

    let a = common::create_test_wav(music_dir.path(), "a.wav");
    process_event_batch(&[create_event(&a)], &db, data_dir.path());
    let id = track_id(&db, &a).unwrap();
    {
        let conn = db.lock().unwrap();
        library_repo::increment_play_count(&conn, id).unwrap();
    }

    let (changed, removed) = process_event_batch(&[modify_event(&a)], &db, data_dir.path());

    assert!(changed);
    assert!(removed.is_empty());
    assert_eq!(track_id(&db, &a), Some(id));
    let conn = db.lock().unwrap();
    let track = library_repo::get_track_by_id(&conn, id).unwrap().unwrap();
    assert_eq!(track.play_count, 1);
}

#[test]
fn batch_removes_deleted_files() {
    let music_dir = tempfile::tempdir().unwrap();
    let data_dir = tempfile::tempdir().unwrap();
    let db = Arc::new(Mutex::new(common::create_test_db()));

    let a = common::create_test_wav(music_dir.path(), "a.wav");
    process_event_batch(&[create_event(&a)], &db, data_dir.path());
    let id = track_id(&db, &a).unwrap();

    std::fs::remove_file(&a).unwrap();
    let (changed, removed) = process_event_batch(&[remove_event(&a)], &db, data_dir.path());

    assert!(changed);
    assert_eq!(removed, vec![id]);
    assert!(track_id(&db, &a).is_none());
}

/// Regression: a file that cannot be reached right now (permissions pulled,
/// I/O error) is not a deleted file. Removing its row would throw away the
/// play count and playlist membership for something still on disk.
#[cfg(unix)]
#[test]
fn batch_keeps_tracks_that_are_unreadable_but_not_deleted() {
    use std::os::unix::fs::PermissionsExt;

    let music_dir = tempfile::tempdir().unwrap();
    let data_dir = tempfile::tempdir().unwrap();
    let db = Arc::new(Mutex::new(common::create_test_db()));

    let a = common::create_test_wav(music_dir.path(), "a.wav");
    process_event_batch(&[create_event(&a)], &db, data_dir.path());
    let id = track_id(&db, &a).expect("imported");

    std::fs::set_permissions(music_dir.path(), std::fs::Permissions::from_mode(0o000)).unwrap();
    let unreachable = std::fs::metadata(&a).is_err();
    let (_, removed) =
        process_event_batch(&[modify_event(&a), remove_event(&a)], &db, data_dir.path());
    std::fs::set_permissions(music_dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();

    // root ignores directory permissions, so there is nothing to test there.
    if !unreachable {
        return;
    }
    assert!(removed.is_empty());
    assert_eq!(track_id(&db, &a), Some(id));
}

/// A lone rename half, as inotify reports a path moved into or out of the
/// watched tree (it always carries a tracker).
fn rename_half(mode: RenameMode, path: &std::path::Path) -> notify::Event {
    notify::Event::new(EventKind::Modify(ModifyKind::Name(mode)))
        .add_path(path.to_path_buf())
        .set_tracker(1)
}

fn rename_both(from: &std::path::Path, to: &std::path::Path) -> notify::Event {
    notify::Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))
        .add_path(from.to_path_buf())
        .add_path(to.to_path_buf())
        .set_tracker(1)
}

/// Regression: moving a folder into the watched tree is one event for the
/// folder and none for the files in it, so the folder itself must be scanned.
#[test]
fn batch_imports_the_files_of_a_folder_moved_in() {
    let music_dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let data_dir = tempfile::tempdir().unwrap();
    let db = Arc::new(Mutex::new(common::create_test_db()));

    let source = outside.path().join("Album");
    std::fs::create_dir_all(source.join("disc2")).unwrap();
    common::create_test_wav(&source, "a.wav");
    common::create_test_wav(&source.join("disc2"), "b.wav");
    let album = music_dir.path().join("Album");
    std::fs::rename(&source, &album).unwrap();

    let (changed, removed) =
        process_event_batch(&[rename_half(RenameMode::To, &album)], &db, data_dir.path());

    assert!(changed);
    assert!(removed.is_empty());
    assert!(track_id(&db, &album.join("a.wav")).is_some());
    assert!(track_id(&db, &album.join("disc2").join("b.wav")).is_some());
}

/// A copied folder: files written before the watch on the new folder was in
/// place are never reported one by one.
#[test]
fn batch_imports_the_files_of_a_created_folder() {
    let music_dir = tempfile::tempdir().unwrap();
    let data_dir = tempfile::tempdir().unwrap();
    let db = Arc::new(Mutex::new(common::create_test_db()));

    let album = music_dir.path().join("Album");
    std::fs::create_dir(&album).unwrap();
    let a = common::create_test_wav(&album, "a.wav");
    let folder_created =
        notify::Event::new(EventKind::Create(CreateKind::Folder)).add_path(album.clone());

    let (changed, _) =
        process_event_batch(&[folder_created, create_event(&a)], &db, data_dir.path());

    assert!(changed);
    assert!(track_id(&db, &a).is_some());
}

/// Regression: a folder moved out of the watched tree (or to the trash) is
/// one event for the folder only; its tracks stayed in the library as rows
/// pointing at files that no longer exist.
#[test]
fn batch_removes_the_tracks_of_a_folder_moved_out() {
    let music_dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let data_dir = tempfile::tempdir().unwrap();
    let db = Arc::new(Mutex::new(common::create_test_db()));

    let album = music_dir.path().join("Album");
    let sibling = music_dir.path().join("Album 2");
    std::fs::create_dir_all(album.join("disc2")).unwrap();
    std::fs::create_dir(&sibling).unwrap();
    let a = common::create_test_wav(&album, "a.wav");
    let b = common::create_test_wav(&album.join("disc2"), "b.wav");
    let kept = common::create_test_wav(&sibling, "c.wav");
    process_event_batch(
        &[create_event(&a), create_event(&b), create_event(&kept)],
        &db,
        data_dir.path(),
    );
    let mut expected = vec![track_id(&db, &a).unwrap(), track_id(&db, &b).unwrap()];
    expected.sort_unstable();

    std::fs::rename(&album, outside.path().join("Album")).unwrap();
    let (changed, mut removed) = process_event_batch(
        &[rename_half(RenameMode::From, &album)],
        &db,
        data_dir.path(),
    );
    removed.sort_unstable();

    assert!(changed);
    assert_eq!(removed, expected);
    assert!(track_id(&db, &a).is_none());
    assert!(track_id(&db, &b).is_none());
    assert!(track_id(&db, &kept).is_some());
}

#[test]
fn batch_removes_the_tracks_of_a_deleted_folder() {
    let music_dir = tempfile::tempdir().unwrap();
    let data_dir = tempfile::tempdir().unwrap();
    let db = Arc::new(Mutex::new(common::create_test_db()));

    let album = music_dir.path().join("Album");
    std::fs::create_dir(&album).unwrap();
    let a = common::create_test_wav(&album, "a.wav");
    process_event_batch(&[create_event(&a)], &db, data_dir.path());
    let id = track_id(&db, &a).unwrap();

    std::fs::remove_dir_all(&album).unwrap();
    let folder_removed =
        notify::Event::new(EventKind::Remove(RemoveKind::Folder)).add_path(album.clone());
    let (changed, removed) = process_event_batch(&[folder_removed], &db, data_dir.path());

    assert!(changed);
    assert_eq!(removed, vec![id]);
}

/// A folder renamed inside the tree keeps its rows (ids, play counts) and is
/// not parsed again; one whose files were never in the library is scanned.
#[test]
fn batch_renamed_folder_keeps_rows_and_untracked_one_is_imported() {
    let music_dir = tempfile::tempdir().unwrap();
    let data_dir = tempfile::tempdir().unwrap();
    let db = Arc::new(Mutex::new(common::create_test_db()));

    let old = music_dir.path().join("Old");
    std::fs::create_dir(&old).unwrap();
    let a = common::create_test_wav(&old, "a.wav");
    process_event_batch(&[create_event(&a)], &db, data_dir.path());
    let id = track_id(&db, &a).unwrap();

    let new = music_dir.path().join("New");
    std::fs::rename(&old, &new).unwrap();
    let (changed, removed) = process_event_batch(&[rename_both(&old, &new)], &db, data_dir.path());
    assert!(changed);
    assert!(removed.is_empty());
    assert_eq!(track_id(&db, &new.join("a.wav")), Some(id));

    // Files that appeared without an event of their own, then a rename.
    let quiet = music_dir.path().join("Quiet");
    std::fs::create_dir(&quiet).unwrap();
    common::create_test_wav(&quiet, "q.wav");
    let loud = music_dir.path().join("Loud");
    std::fs::rename(&quiet, &loud).unwrap();
    let (changed, _) = process_event_batch(&[rename_both(&quiet, &loud)], &db, data_dir.path());
    assert!(changed);
    assert!(track_id(&db, &loud.join("q.wav")).is_some());
}

/// Unmounting a drive is reported as the removal of every watched folder on
/// it. The files are out of reach, not deleted — dropping their rows would
/// cost the play counts and playlists of a whole drive each time it is
/// unplugged.
#[test]
fn batch_keeps_the_tracks_of_an_unmounted_folder() {
    let music_dir = tempfile::tempdir().unwrap();
    let data_dir = tempfile::tempdir().unwrap();
    let db = Arc::new(Mutex::new(common::create_test_db()));

    let album = music_dir.path().join("Album");
    std::fs::create_dir(&album).unwrap();
    let a = common::create_test_wav(&album, "a.wav");
    process_event_batch(&[create_event(&a)], &db, data_dir.path());
    let id = track_id(&db, &a).unwrap();

    // What is left once the filesystem is gone: nothing at these paths.
    std::fs::remove_dir_all(&album).unwrap();
    let unmounted = notify::Event::new(EventKind::Remove(RemoveKind::Other))
        .add_path(album.clone())
        .set_info("unmount");
    let (changed, removed) =
        process_event_batch(&[modify_event(&a), unmounted], &db, data_dir.path());

    assert!(!changed);
    assert!(removed.is_empty());
    assert_eq!(track_id(&db, &a), Some(id));
}

/// Regression: on a library that is its own mount point the trash is inside
/// the watched tree, so trashing is a rename within it. The file must leave
/// the library — not be repointed at, or imported from, the trash.
#[test]
fn batch_treats_a_move_to_the_trash_as_a_removal() {
    let music_dir = tempfile::tempdir().unwrap();
    let data_dir = tempfile::tempdir().unwrap();
    let db = Arc::new(Mutex::new(common::create_test_db()));
    let trash = music_dir.path().join(".Trash-1000").join("files");
    std::fs::create_dir_all(&trash).unwrap();

    // Trashed from a file manager: the row is still there.
    let a = common::create_test_wav(music_dir.path(), "a.wav");
    process_event_batch(&[create_event(&a)], &db, data_dir.path());
    let id = track_id(&db, &a).unwrap();
    let trashed_a = trash.join("a.wav");
    std::fs::rename(&a, &trashed_a).unwrap();
    let (changed, removed) = process_event_batch(
        &[
            rename_half(RenameMode::From, &a),
            rename_half(RenameMode::To, &trashed_a),
            rename_both(&a, &trashed_a),
        ],
        &db,
        data_dir.path(),
    );
    assert!(changed);
    assert_eq!(removed, vec![id]);
    assert!(track_id(&db, &trashed_a).is_none());

    // Trashed from the app: the row is already gone when the event arrives.
    let b = common::create_test_wav(music_dir.path(), "b.wav");
    let trashed_b = trash.join("b.wav");
    std::fs::rename(&b, &trashed_b).unwrap();
    let (_, removed) = process_event_batch(
        &[
            rename_half(RenameMode::To, &trashed_b),
            rename_both(&b, &trashed_b),
        ],
        &db,
        data_dir.path(),
    );
    assert!(removed.is_empty());
    assert!(track_id(&db, &trashed_b).is_none());
}

#[test]
fn batch_treats_a_folder_moved_to_the_trash_as_a_removal_and_back_as_new() {
    let music_dir = tempfile::tempdir().unwrap();
    let data_dir = tempfile::tempdir().unwrap();
    let db = Arc::new(Mutex::new(common::create_test_db()));
    let trash = music_dir.path().join(".Trash-1000").join("files");
    std::fs::create_dir_all(&trash).unwrap();

    let album = music_dir.path().join("Album");
    std::fs::create_dir(&album).unwrap();
    let a = common::create_test_wav(&album, "a.wav");
    process_event_batch(&[create_event(&a)], &db, data_dir.path());
    let id = track_id(&db, &a).unwrap();

    let trashed = trash.join("Album");
    std::fs::rename(&album, &trashed).unwrap();
    let (_, removed) = process_event_batch(
        &[
            rename_half(RenameMode::From, &album),
            rename_half(RenameMode::To, &trashed),
            rename_both(&album, &trashed),
        ],
        &db,
        data_dir.path(),
    );
    assert_eq!(removed, vec![id]);
    assert!(track_id(&db, &trashed.join("a.wav")).is_none());

    // Restored from the trash: it is in the library again.
    std::fs::rename(&trashed, &album).unwrap();
    let (changed, _) = process_event_batch(
        &[
            rename_half(RenameMode::From, &trashed),
            rename_half(RenameMode::To, &album),
            rename_both(&trashed, &album),
        ],
        &db,
        data_dir.path(),
    );
    assert!(changed);
    assert!(track_id(&db, &a).is_some());
}
