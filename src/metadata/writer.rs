use lofty::config::WriteOptions;
use lofty::file::{TaggedFile, TaggedFileExt};
use lofty::tag::{Accessor, Tag, TagExt, TagType};
use std::path::Path;

use crate::error::AppError;
use crate::metadata::reader::{error_chain, read_tagged_file};

pub fn write_metadata(
    file_path: &str,
    title: Option<&str>,
    artist: Option<&str>,
    album: Option<&str>,
) -> Result<(), AppError> {
    let path = Path::new(file_path);
    let tagged_file = read_tagged_file(path).map_err(|e| {
        AppError::MetadataWrite(format!("Failed to read file: {}", error_chain(&e)))
    })?;

    let mut tag = tag_to_edit(&tagged_file);
    if let Some(t) = title {
        tag.set_title(t.to_string());
    }
    if let Some(a) = artist {
        tag.set_artist(a.to_string());
    }
    if let Some(a) = album {
        tag.set_album(a.to_string());
    }
    tag.save_to_path(path, WriteOptions::default())
        .map_err(|e| AppError::MetadataWrite(format!("Failed to save tag: {}", error_chain(&e))))
}

/// The tag the edit is saved in: a copy of the one the reader shows (the
/// file's primary tag, else its first), or a new primary tag when the file
/// has none.
///
/// An `ID3v1` tag is not edited in place. It holds 30 Latin-1 characters per
/// field, and lofty saves anything else as `?` without an error — a Chinese
/// title would be destroyed. Its fields are carried over to a tag of the
/// file's primary type (`ID3v2` for MP3) instead, which the reader prefers
/// from then on; the `ID3v1` tag stays in the file as it was.
fn tag_to_edit(tagged_file: &TaggedFile) -> Tag {
    let primary_type = tagged_file.primary_tag_type();
    let Some(existing) = tagged_file
        .primary_tag()
        .or_else(|| tagged_file.first_tag())
    else {
        return Tag::new(primary_type);
    };
    let mut tag = existing.clone();
    if tag.tag_type() == TagType::Id3v1 && primary_type != TagType::Id3v1 {
        tag.re_map(primary_type);
    }
    tag
}
