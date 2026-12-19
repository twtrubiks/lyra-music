//! Multi-selection in a track list: click, Ctrl+click, Shift+click, arrows.
//! `ids` is always the list as shown, in display order.

use std::collections::HashSet;
use std::hash::BuildHasher;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Selection {
    pub selected: HashSet<i64>,
    /// Where the anchor was last set (for Shift+click and Shift+arrows).
    pub anchor: Option<usize>,
    /// The keyboard cursor (moves on every arrow press).
    pub focused: Option<usize>,
}

impl Selection {
    fn single(ids: &[i64], index: usize) -> Self {
        Self {
            selected: HashSet::from([ids[index]]),
            anchor: Some(index),
            focused: Some(index),
        }
    }

    fn range(ids: &[i64], anchor: usize, focus: usize, keep: HashSet<i64>) -> Self {
        let (start, end) = (anchor.min(focus), anchor.max(focus));
        let mut selected = keep;
        selected.extend(ids[start..=end].iter().copied());
        Self {
            selected,
            anchor: Some(anchor),
            focused: Some(focus),
        }
    }
}

/// Plain click: select only this track and set the anchor.
pub fn select_single(ids: &[i64], index: usize) -> Selection {
    Selection::single(ids, index)
}

/// Ctrl+click: toggle the clicked track in or out, and set the anchor.
pub fn toggle_single(prev: &Selection, ids: &[i64], index: usize) -> Selection {
    let mut selected = prev.selected.clone();
    if !selected.remove(&ids[index]) {
        selected.insert(ids[index]);
    }
    Selection {
        selected,
        anchor: Some(index),
        focused: Some(index),
    }
}

/// Shift+click: select from the anchor to the clicked row, keeping anything
/// Ctrl-selected outside the range. The anchor does not move. Without an
/// anchor it behaves like a plain click.
pub fn select_range(prev: &Selection, ids: &[i64], index: usize) -> Selection {
    match prev.anchor {
        None => Selection::single(ids, index),
        Some(anchor) => {
            Selection::range(ids, anchor.min(ids.len() - 1), index, prev.selected.clone())
        }
    }
}

/// Ctrl+A: everything shown. Anchor and focus are reset.
pub fn select_all(ids: &[i64]) -> Selection {
    Selection {
        selected: ids.iter().copied().collect(),
        anchor: None,
        focused: None,
    }
}

/// Right click: a row already in the selection keeps the selection; any
/// other row replaces it.
pub fn resolve_context_click(prev: &Selection, ids: &[i64], index: usize) -> Selection {
    if prev.selected.contains(&ids[index]) {
        prev.clone()
    } else {
        Selection::single(ids, index)
    }
}

/// After a batch delete: drop the deleted ids, reset anchor and focus.
pub fn remove_from_selection<S: BuildHasher>(
    prev: &Selection,
    deleted: &HashSet<i64, S>,
) -> Selection {
    Selection {
        selected: prev
            .selected
            .iter()
            .filter(|id| !deleted.contains(id))
            .copied()
            .collect(),
        anchor: None,
        focused: None,
    }
}

fn clamped_focus(prev: &Selection, len: usize) -> Option<usize> {
    prev.focused.map(|f| f.min(len - 1))
}

/// Arrow down: move the focus down and select only that row.
pub fn move_focus_down(prev: &Selection, ids: &[i64]) -> Selection {
    if ids.is_empty() {
        return prev.clone();
    }
    let next = clamped_focus(prev, ids.len()).map_or(0, |f| (f + 1).min(ids.len() - 1));
    Selection::single(ids, next)
}

/// Arrow up: move the focus up and select only that row.
pub fn move_focus_up(prev: &Selection, ids: &[i64]) -> Selection {
    if ids.is_empty() {
        return prev.clone();
    }
    let next = clamped_focus(prev, ids.len()).map_or(ids.len() - 1, |f| f.saturating_sub(1));
    Selection::single(ids, next)
}

/// Shift+arrow down: the anchor stays, the focus moves down, the range is selected.
pub fn extend_selection_down(prev: &Selection, ids: &[i64]) -> Selection {
    if ids.is_empty() {
        return prev.clone();
    }
    let anchor = prev.anchor.unwrap_or(0).min(ids.len() - 1);
    let focus = clamped_focus(prev, ids.len()).map_or(0, |f| (f + 1).min(ids.len() - 1));
    Selection::range(ids, anchor, focus, HashSet::new())
}

/// Shift+arrow up: the anchor stays, the focus moves up, the range is selected.
pub fn extend_selection_up(prev: &Selection, ids: &[i64]) -> Selection {
    if ids.is_empty() {
        return prev.clone();
    }
    let anchor = prev.anchor.unwrap_or(ids.len() - 1).min(ids.len() - 1);
    let focus = clamped_focus(prev, ids.len()).map_or(ids.len() - 1, |f| f.saturating_sub(1));
    Selection::range(ids, anchor, focus, HashSet::new())
}

/// The selected ids in display order.
pub fn selected_in_order(ids: &[i64], selection: &Selection) -> Vec<i64> {
    ids.iter()
        .copied()
        .filter(|id| selection.selected.contains(id))
        .collect()
}

/// Ids to carry when a row starts a drag: the whole selection (in display
/// order) if the dragged row is part of it, otherwise just that row.
pub fn resolve_drag_ids(ids: &[i64], selection: &Selection, dragged: i64) -> Vec<i64> {
    if selection.selected.contains(&dragged) {
        selected_in_order(ids, selection)
    } else {
        vec![dragged]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IDS: [i64; 5] = [10, 20, 30, 40, 50];

    fn set(ids: &[i64]) -> HashSet<i64> {
        ids.iter().copied().collect()
    }

    #[test]
    fn click_selects_one_and_sets_anchor() {
        let s = select_single(&IDS, 2);
        assert_eq!(s.selected, set(&[30]));
        assert_eq!((s.anchor, s.focused), (Some(2), Some(2)));
    }

    #[test]
    fn ctrl_click_toggles() {
        let s = toggle_single(&select_single(&IDS, 0), &IDS, 2);
        assert_eq!(s.selected, set(&[10, 30]));
        let s = toggle_single(&s, &IDS, 0);
        assert_eq!(s.selected, set(&[30]));
        assert_eq!(s.anchor, Some(0));
    }

    #[test]
    fn shift_click_selects_range_and_keeps_anchor() {
        let s = select_range(&select_single(&IDS, 3), &IDS, 1);
        assert_eq!(s.selected, set(&[20, 30, 40]));
        assert_eq!((s.anchor, s.focused), (Some(3), Some(1)));
    }

    #[test]
    fn shift_click_keeps_ctrl_selected_rows_outside_the_range() {
        let s = toggle_single(&select_single(&IDS, 0), &IDS, 3);
        let s = select_range(&s, &IDS, 4);
        assert_eq!(s.selected, set(&[10, 40, 50]));
    }

    #[test]
    fn shift_click_without_anchor_is_a_plain_click() {
        let s = select_range(&Selection::default(), &IDS, 2);
        assert_eq!(s.selected, set(&[30]));
    }

    #[test]
    fn select_all_resets_anchor() {
        let s = select_all(&IDS);
        assert_eq!(s.selected.len(), 5);
        assert_eq!((s.anchor, s.focused), (None, None));
    }

    #[test]
    fn context_click_keeps_selection_only_when_inside_it() {
        let two = toggle_single(&select_single(&IDS, 0), &IDS, 1);
        assert_eq!(resolve_context_click(&two, &IDS, 1), two);
        assert_eq!(resolve_context_click(&two, &IDS, 4).selected, set(&[50]));
    }

    #[test]
    fn arrows_move_and_clamp() {
        let s = move_focus_down(&Selection::default(), &IDS);
        assert_eq!(s.focused, Some(0));
        let s = move_focus_up(&Selection::default(), &IDS);
        assert_eq!(s.focused, Some(4));
        let s = move_focus_down(&select_single(&IDS, 4), &IDS);
        assert_eq!(s.focused, Some(4));
        let s = move_focus_up(&select_single(&IDS, 0), &IDS);
        assert_eq!(s.focused, Some(0));
        assert_eq!(
            move_focus_down(&Selection::default(), &[]),
            Selection::default()
        );
    }

    #[test]
    fn arrows_survive_a_list_that_got_shorter() {
        // Focus was on row 4 of a list that now has two rows.
        let s = move_focus_up(&select_single(&IDS, 4), &IDS[..2]);
        assert_eq!(s.focused, Some(0));
        let s = extend_selection_down(&select_single(&IDS, 4), &IDS[..2]);
        assert_eq!((s.anchor, s.focused), (Some(1), Some(1)));
    }

    #[test]
    fn shift_arrows_grow_and_shrink_the_range() {
        let s = extend_selection_down(&select_single(&IDS, 1), &IDS);
        let s = extend_selection_down(&s, &IDS);
        assert_eq!(s.selected, set(&[20, 30, 40]));
        let s = extend_selection_up(&s, &IDS);
        assert_eq!(s.selected, set(&[20, 30]));
        assert_eq!(s.anchor, Some(1));
    }

    #[test]
    fn removing_deleted_ids_resets_anchor() {
        let s = remove_from_selection(&select_all(&IDS), &set(&[10, 50]));
        assert_eq!(s.selected, set(&[20, 30, 40]));
        assert_eq!(s.anchor, None);
    }

    #[test]
    fn drag_carries_selection_only_when_dragging_a_selected_row() {
        let s = toggle_single(&select_single(&IDS, 3), &IDS, 0);
        assert_eq!(resolve_drag_ids(&IDS, &s, 40), vec![10, 40]);
        assert_eq!(resolve_drag_ids(&IDS, &s, 20), vec![20]);
    }
}
