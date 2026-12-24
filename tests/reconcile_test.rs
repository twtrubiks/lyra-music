mod common;

use std::path::Path;
use std::sync::{Arc, Mutex};

use lyra_music_lib::service::library::{import_audio_files, reconcile_folder};
use lyra_music_lib::storage::library_repo;

type Db = Arc<Mutex<rusqlite::Connection>>;

fn new_db() -> Db {
    Arc::new(Mutex::new(common::create_test_db()))
}

fn import(db: &Db, data_dir: &Path, files: &[&Path]) {
    let paths: Vec<String> = files
        .iter()
        .map(|p| p.to_str().unwrap().to_string())
        .collect();
    let result = import_audio_files(db, data_dir, &paths);
    assert_eq!(result.tracks.len(), files.len());
}

fn track_id(db: &Db, path: &Path) -> Option<i64> {
    let conn = db.lock().unwrap();
    library_repo::get_track_id_by_path(&conn, path.to_str().unwrap()).unwrap()
}

/// What changed on disk while the app was not running is picked up: new
/// files come in, rows of deleted files go, and what is unchanged keeps its
/// row (id, play count) without being parsed again.
#[test]
fn reconcile_imports_new_files_and_removes_deleted_ones() {
    let music = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let db = new_db();
    let kept = common::create_test_wav(music.path(), "kept.wav");
    let deleted = common::create_test_wav(music.path(), "deleted.wav");
    import(&db, data.path(), &[&kept, &deleted]);
    let kept_id = track_id(&db, &kept).unwrap();
    let deleted_id = track_id(&db, &deleted).unwrap();
    {
        let conn = db.lock().unwrap();
        library_repo::increment_play_count(&conn, kept_id).unwrap();
    }

    std::fs::remove_file(&deleted).unwrap();
    std::fs::create_dir(music.path().join("New Album")).unwrap();
    let added = common::create_test_wav(&music.path().join("New Album"), "added.wav");

    let result = reconcile_folder(&db, data.path(), music.path().to_str().unwrap());

    assert_eq!(result.added, 1);
    assert_eq!(result.removed_ids, vec![deleted_id]);
    assert!(track_id(&db, &added).is_some());
    assert!(track_id(&db, &deleted).is_none());
    assert_eq!(track_id(&db, &kept), Some(kept_id));
    let conn = db.lock().unwrap();
    let track = library_repo::get_track_by_id(&conn, kept_id)
        .unwrap()
        .unwrap();
    assert_eq!(track.play_count, 1);
}

#[test]
fn reconcile_of_an_unchanged_folder_changes_nothing() {
    let music = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let db = new_db();
    let a = common::create_test_wav(music.path(), "a.wav");
    import(&db, data.path(), &[&a]);

    let result = reconcile_folder(&db, data.path(), music.path().to_str().unwrap());

    assert_eq!(result.added, 0);
    assert!(result.removed_ids.is_empty());
}

/// An external drive that is not plugged in: the folder is missing, or —
/// for a mount point — there but empty. Neither says the files were
/// deleted; removing the rows would cost a whole drive's play counts and
/// playlists every time the app starts without it.
#[test]
fn reconcile_keeps_everything_when_the_folder_is_missing_or_empty() {
    let music = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let db = new_db();
    let a = common::create_test_wav(music.path(), "a.wav");
    import(&db, data.path(), &[&a]);
    let id = track_id(&db, &a).unwrap();
    let folder = music.path().to_str().unwrap().to_string();

    std::fs::remove_file(&a).unwrap();
    let result = reconcile_folder(&db, data.path(), &folder);
    assert!(result.removed_ids.is_empty(), "empty folder");

    drop(music);
    let result = reconcile_folder(&db, data.path(), &folder);
    assert!(result.removed_ids.is_empty(), "missing folder");
    assert_eq!(track_id(&db, &a), Some(id));
}

/// A file that cannot be reached is not a deleted file.
#[cfg(unix)]
#[test]
fn reconcile_keeps_tracks_it_cannot_reach() {
    use std::os::unix::fs::PermissionsExt;

    let music = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let db = new_db();
    let locked_dir = music.path().join("Locked");
    std::fs::create_dir(&locked_dir).unwrap();
    let locked = common::create_test_wav(&locked_dir, "locked.wav");
    let open = common::create_test_wav(music.path(), "open.wav");
    import(&db, data.path(), &[&locked, &open]);

    std::fs::set_permissions(&locked_dir, std::fs::Permissions::from_mode(0o000)).unwrap();
    let unreachable = std::fs::metadata(&locked).is_err();
    let result = reconcile_folder(&db, data.path(), music.path().to_str().unwrap());
    std::fs::set_permissions(&locked_dir, std::fs::Permissions::from_mode(0o755)).unwrap();

    // root ignores directory permissions, so there is nothing to test there.
    if !unreachable {
        return;
    }
    assert!(result.removed_ids.is_empty());
    assert!(track_id(&db, &locked).is_some());
}

/// Tracks imported from a trash directory by versions that did not skip it
/// are dropped: a scan no longer lists them.
#[test]
fn reconcile_removes_tracks_that_sit_in_the_trash() {
    let music = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let db = new_db();
    let trash = music.path().join(".Trash-1000").join("files");
    std::fs::create_dir_all(&trash).unwrap();
    let trashed = common::create_test_wav(&trash, "trashed.wav");
    let kept = common::create_test_wav(music.path(), "kept.wav");
    import(&db, data.path(), &[&trashed, &kept]);
    let trashed_id = track_id(&db, &trashed).unwrap();

    let result = reconcile_folder(&db, data.path(), music.path().to_str().unwrap());

    assert_eq!(result.removed_ids, vec![trashed_id]);
    assert!(track_id(&db, &kept).is_some());
}

/// Tracks outside the folder — another library folder, or files dropped in
/// one by one — are none of this folder's business.
#[test]
fn reconcile_leaves_tracks_outside_the_folder_alone() {
    let music = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let db = new_db();
    let inside = common::create_test_wav(music.path(), "inside.wav");
    let outside = common::create_test_wav(elsewhere.path(), "outside.wav");
    import(&db, data.path(), &[&inside, &outside]);
    std::fs::remove_file(&outside).unwrap();

    let result = reconcile_folder(&db, data.path(), music.path().to_str().unwrap());

    assert!(result.removed_ids.is_empty());
    assert!(track_id(&db, &outside).is_some());
}

/// Deleting an artist's only album leaves an empty artist folder behind.
/// Those tracks are gone and must be removed — an empty directory inside the
/// library is not taken for an unmounted drive.
#[test]
fn reconcile_removes_tracks_under_a_directory_left_empty() {
    let music = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let db = new_db();
    let artist = music.path().join("Artist");
    std::fs::create_dir_all(artist.join("Album")).unwrap();
    let gone = common::create_test_wav(&artist.join("Album"), "gone.wav");
    let kept = common::create_test_wav(music.path(), "kept.wav");
    import(&db, data.path(), &[&gone, &kept]);
    let gone_id = track_id(&db, &gone).unwrap();

    std::fs::remove_dir_all(artist.join("Album")).unwrap();

    let result = reconcile_folder(&db, data.path(), music.path().to_str().unwrap());

    assert_eq!(result.removed_ids, vec![gone_id]);
    assert!(track_id(&db, &kept).is_some());
}
