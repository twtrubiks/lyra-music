//! Which action a key press means. Keys are named as GPUI names them
//! (`space`, `left`, `escape`, `pageup`, ...); `ctrl` is Ctrl or Cmd.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyInput<'a> {
    pub key: &'a str,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAction {
    PlayPause,
    SeekBack,
    SeekForward,
    VolumeUp,
    VolumeDown,
    Next,
    Previous,
    Shuffle,
    Repeat,
    MiniToggle,
    LyricsToggle,
    Dismiss,
    FocusSearch,
    RevealPlaying,
    ShowShortcuts,
}

/// The global shortcuts. They do not apply while a text field has focus:
/// the caller checks that.
pub fn map_key_to_action(input: KeyInput) -> Option<KeyAction> {
    if input.ctrl {
        // Other Ctrl/Cmd combinations belong to their own context (such as
        // Ctrl+Shift+↑ to reorder) and must not fall through to the
        // single-key actions below.
        return match input.key {
            "f" if !input.shift && !input.alt => Some(KeyAction::FocusSearch),
            "j" if !input.shift && !input.alt => Some(KeyAction::RevealPlaying),
            _ => None,
        };
    }
    match input.key {
        "space" => Some(KeyAction::PlayPause),
        "left" => Some(KeyAction::SeekBack),
        "right" => Some(KeyAction::SeekForward),
        "up" => Some(KeyAction::VolumeUp),
        "down" => Some(KeyAction::VolumeDown),
        "n" if !input.shift => Some(KeyAction::Next),
        "p" if !input.shift => Some(KeyAction::Previous),
        "s" if !input.shift => Some(KeyAction::Shuffle),
        "r" if !input.shift => Some(KeyAction::Repeat),
        "m" if !input.shift => Some(KeyAction::MiniToggle),
        "l" if !input.shift => Some(KeyAction::LyricsToggle),
        // Closes the topmost thing: the lyrics panel, then mini mode.
        "escape" => Some(KeyAction::Dismiss),
        "?" => Some(KeyAction::ShowShortcuts),
        "/" if input.shift => Some(KeyAction::ShowShortcuts),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DismissTarget {
    Lyrics,
    Mini,
}

/// Escape closes the lyrics panel first, otherwise leaves mini mode. In mini
/// mode the panel is not shown, so a leftover "lyrics open" does not count.
pub fn resolve_dismiss_target(mini_mode: bool, show_lyrics: bool) -> DismissTarget {
    if !mini_mode && show_lyrics {
        DismissTarget::Lyrics
    } else {
        DismissTarget::Mini
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteAction {
    Remove,
    Trash,
}

/// Delete in a focused track list: Delete removes (as the context menu's
/// "Remove" does), Shift+Delete moves to the trash. Backspace is
/// deliberately not mapped.
pub fn map_track_list_delete_key(input: KeyInput) -> Option<DeleteAction> {
    if input.key != "delete" || input.ctrl || input.alt {
        return None;
    }
    Some(if input.shift {
        DeleteAction::Trash
    } else {
        DeleteAction::Remove
    })
}

const SEEK_STEP_SECS: f64 = 5.0;
const SEEK_PAGE_SECS: f64 = 30.0;

/// Position to seek to for a key pressed on the progress bar, or `None`
/// when the key is not a seek key or nothing is loaded.
pub fn seek_key_target(key: &str, position_secs: f64, duration_secs: f64) -> Option<f64> {
    if duration_secs <= 0.0 {
        return None;
    }
    let target = match key {
        "right" | "up" => position_secs + SEEK_STEP_SECS,
        "left" | "down" => position_secs - SEEK_STEP_SECS,
        "pageup" => position_secs + SEEK_PAGE_SECS,
        "pagedown" => position_secs - SEEK_PAGE_SECS,
        "home" => 0.0,
        "end" => duration_secs,
        _ => return None,
    };
    Some(target.clamp(0.0, duration_secs))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(key: &str) -> KeyInput<'_> {
        KeyInput {
            key,
            ctrl: false,
            shift: false,
            alt: false,
        }
    }

    #[test]
    fn shift_with_a_letter_is_not_a_shortcut() {
        for key in ["n", "p", "s", "r", "m", "l"] {
            let input = KeyInput {
                shift: true,
                ..plain(key)
            };
            assert_eq!(map_key_to_action(input), None, "shift+{key}");
        }
    }

    fn ctrl(key: &str) -> KeyInput<'_> {
        KeyInput {
            ctrl: true,
            ..plain(key)
        }
    }

    #[test]
    fn single_keys() {
        assert_eq!(
            map_key_to_action(plain("space")),
            Some(KeyAction::PlayPause)
        );
        assert_eq!(map_key_to_action(plain("left")), Some(KeyAction::SeekBack));
        assert_eq!(map_key_to_action(plain("up")), Some(KeyAction::VolumeUp));
        assert_eq!(map_key_to_action(plain("n")), Some(KeyAction::Next));
        assert_eq!(map_key_to_action(plain("m")), Some(KeyAction::MiniToggle));
        assert_eq!(map_key_to_action(plain("escape")), Some(KeyAction::Dismiss));
        assert_eq!(map_key_to_action(plain("x")), None);
    }

    #[test]
    fn question_mark_in_either_spelling() {
        assert_eq!(
            map_key_to_action(plain("?")),
            Some(KeyAction::ShowShortcuts)
        );
        let shifted_slash = KeyInput {
            shift: true,
            ..plain("/")
        };
        assert_eq!(
            map_key_to_action(shifted_slash),
            Some(KeyAction::ShowShortcuts)
        );
        assert_eq!(map_key_to_action(plain("/")), None);
    }

    #[test]
    fn ctrl_combinations_do_not_trigger_single_key_actions() {
        assert_eq!(map_key_to_action(ctrl("f")), Some(KeyAction::FocusSearch));
        assert_eq!(map_key_to_action(ctrl("j")), Some(KeyAction::RevealPlaying));
        assert_eq!(map_key_to_action(ctrl("n")), None);
        assert_eq!(map_key_to_action(ctrl("up")), None);
        assert_eq!(map_key_to_action(ctrl("space")), None);
    }

    #[test]
    fn escape_closes_lyrics_before_mini_mode() {
        assert_eq!(resolve_dismiss_target(false, true), DismissTarget::Lyrics);
        assert_eq!(resolve_dismiss_target(false, false), DismissTarget::Mini);
        assert_eq!(resolve_dismiss_target(true, true), DismissTarget::Mini);
    }

    #[test]
    fn delete_keys() {
        assert_eq!(
            map_track_list_delete_key(plain("delete")),
            Some(DeleteAction::Remove)
        );
        let shifted = KeyInput {
            shift: true,
            ..plain("delete")
        };
        assert_eq!(
            map_track_list_delete_key(shifted),
            Some(DeleteAction::Trash)
        );
        assert_eq!(map_track_list_delete_key(ctrl("delete")), None);
        assert_eq!(map_track_list_delete_key(plain("backspace")), None);
    }

    #[test]
    fn seek_keys_step_page_and_clamp() {
        assert_eq!(seek_key_target("right", 10.0, 100.0), Some(15.0));
        assert_eq!(seek_key_target("left", 2.0, 100.0), Some(0.0));
        assert_eq!(seek_key_target("pageup", 90.0, 100.0), Some(100.0));
        assert_eq!(seek_key_target("pagedown", 50.0, 100.0), Some(20.0));
        assert_eq!(seek_key_target("home", 50.0, 100.0), Some(0.0));
        assert_eq!(seek_key_target("end", 50.0, 100.0), Some(100.0));
        assert_eq!(seek_key_target("a", 50.0, 100.0), None);
        assert_eq!(seek_key_target("right", 0.0, 0.0), None);
    }
}
