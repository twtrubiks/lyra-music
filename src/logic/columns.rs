//! The five track list columns, in display order: title, artist, album,
//! plays, duration. Widths are fractions of the table; one setting covers
//! every track list in the app.

pub const COLUMN_COUNT: usize = 5;
/// The title identifies a row, so it can never be hidden.
pub const TITLE_COLUMN: usize = 0;
pub const DURATION_COLUMN: usize = COLUMN_COUNT - 1;

pub const DEFAULT_WIDTHS: [f32; COLUMN_COUNT] = [0.3, 0.22, 0.22, 0.13, 0.13];
pub const MIN_WIDTHS: [f32; COLUMN_COUNT] = [0.1, 0.08, 0.08, 0.06, 0.06];
pub const ALL_VISIBLE: [bool; COLUMN_COUNT] = [true; COLUMN_COUNT];

/// Stored widths as read from the settings file: anything unusable (a
/// negative, zero or non-finite width) falls back to the defaults.
pub fn sanitize_widths(widths: [f32; COLUMN_COUNT]) -> [f32; COLUMN_COUNT] {
    if widths.iter().all(|w| w.is_finite() && *w > 0.0) {
        widths
    } else {
        DEFAULT_WIDTHS
    }
}

/// Stored visibility as read from the settings file: the title is always shown.
pub fn sanitize_visibility(mut visibility: [bool; COLUMN_COUNT]) -> [bool; COLUMN_COUNT] {
    visibility[TITLE_COLUMN] = true;
    visibility
}

/// Show or hide one column. The title column and unknown indices are left alone.
pub fn toggle_column(visibility: [bool; COLUMN_COUNT], index: usize) -> [bool; COLUMN_COUNT] {
    let mut next = visibility;
    if index != TITLE_COLUMN && index < COLUMN_COUNT {
        next[index] = !next[index];
    }
    next
}

pub fn visible_columns(visibility: &[bool; COLUMN_COUNT]) -> Vec<usize> {
    (0..COLUMN_COUNT).filter(|&i| visibility[i]).collect()
}

/// Widths of the shown columns as fractions of the table, in display order.
/// Hidden columns give their space to the others in proportion; the stored
/// widths are untouched, so a column comes back at its old size.
pub fn display_widths(widths: &[f32; COLUMN_COUNT], visibility: &[bool; COLUMN_COUNT]) -> Vec<f32> {
    let shown: Vec<f32> = visible_columns(visibility)
        .into_iter()
        .map(|i| widths[i])
        .collect();
    let total: f32 = shown.iter().sum();
    if total <= 0.0 {
        return shown.iter().map(|_| 1.0 / shown.len() as f32).collect();
    }
    shown.iter().map(|w| w / total).collect()
}

/// New widths for two neighbouring columns after dragging the border between
/// them by `delta`. The pair's total is preserved; neither goes below its minimum.
pub fn resize_column_pair(
    start_left: f32,
    start_right: f32,
    delta: f32,
    min_left: f32,
    min_right: f32,
) -> (f32, f32) {
    let total = start_left + start_right;
    let mut left = start_left + delta;
    if left < min_left {
        left = min_left;
    }
    if total - left < min_right {
        left = total - min_right;
    }
    (left, total - left)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    #[test]
    fn title_cannot_be_hidden() {
        assert_eq!(toggle_column(ALL_VISIBLE, TITLE_COLUMN), ALL_VISIBLE);
        assert_eq!(toggle_column(ALL_VISIBLE, 99), ALL_VISIBLE);
        assert!(sanitize_visibility([false; COLUMN_COUNT])[TITLE_COLUMN]);
    }

    #[test]
    fn toggling_hides_and_shows() {
        let hidden = toggle_column(ALL_VISIBLE, 3);
        assert_eq!(visible_columns(&hidden), vec![0, 1, 2, 4]);
        assert_eq!(toggle_column(hidden, 3), ALL_VISIBLE);
    }

    #[test]
    fn hidden_columns_share_their_space_in_proportion() {
        let mut visibility = ALL_VISIBLE;
        visibility[3] = false;
        visibility[4] = false;
        let shown = display_widths(&DEFAULT_WIDTHS, &visibility);
        assert_eq!(shown.len(), 3);
        assert!(close(shown.iter().sum(), 1.0));
        // artist and album were equal and stay equal
        assert!(close(shown[1], shown[2]));
        assert!(close(shown[0] / shown[1], 0.3 / 0.22));
    }

    #[test]
    fn all_shown_widths_sum_to_one() {
        assert!(close(
            display_widths(&DEFAULT_WIDTHS, &ALL_VISIBLE).iter().sum(),
            1.0
        ));
    }

    #[test]
    fn resize_keeps_the_pair_total_and_the_minimums() {
        let (left, right) = resize_column_pair(0.3, 0.2, 0.05, 0.1, 0.08);
        assert!(close(left, 0.35) && close(right, 0.15));
        let (left, right) = resize_column_pair(0.3, 0.2, -0.5, 0.1, 0.08);
        assert!(close(left, 0.1) && close(right, 0.4));
        let (left, right) = resize_column_pair(0.3, 0.2, 0.5, 0.1, 0.08);
        assert!(close(left, 0.42) && close(right, 0.08));
    }

    #[test]
    fn unusable_stored_widths_fall_back_to_defaults() {
        assert_eq!(sanitize_widths([0.3, 0.0, 0.2, 0.1, 0.1]), DEFAULT_WIDTHS);
        assert_eq!(
            sanitize_widths([0.3, f32::NAN, 0.2, 0.1, 0.1]),
            DEFAULT_WIDTHS
        );
        assert_eq!(
            sanitize_widths([0.4, 0.2, 0.2, 0.1, 0.1]),
            [0.4, 0.2, 0.2, 0.1, 0.1]
        );
    }
}
