//! Moving the selected rows one position up or down (playlist tracks, and
//! the playlists themselves in the sidebar).

use std::collections::HashSet;
use std::hash::BuildHasher;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

/// Move all selected ids one position, preserving their relative order.
/// Returns the new order, or `None` when the move is impossible: nothing
/// selected, already at the boundary, a selected id that is not listed, or a
/// list of one.
pub fn move_selected<S: BuildHasher>(
    ids: &[i64],
    selected: &HashSet<i64, S>,
    direction: Direction,
) -> Option<Vec<i64>> {
    if selected.is_empty() || ids.len() <= 1 {
        return None;
    }
    let mut order = ids.to_vec();
    let indices: Vec<usize> = (0..order.len())
        .filter(|&i| selected.contains(&order[i]))
        .collect();
    if indices.len() != selected.len() {
        return None;
    }

    match direction {
        Direction::Up => {
            if indices[0] == 0 {
                return None;
            }
            // Top to bottom, so a block moves as one.
            for &i in &indices {
                order.swap(i - 1, i);
            }
        }
        Direction::Down => {
            if indices[indices.len() - 1] == order.len() - 1 {
                return None;
            }
            for &i in indices.iter().rev() {
                order.swap(i, i + 1);
            }
        }
    }
    Some(order)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(ids: &[i64]) -> HashSet<i64> {
        ids.iter().copied().collect()
    }

    #[test]
    fn moves_one_row() {
        assert_eq!(
            move_selected(&[1, 2, 3], &set(&[2]), Direction::Up),
            Some(vec![2, 1, 3])
        );
        assert_eq!(
            move_selected(&[1, 2, 3], &set(&[2]), Direction::Down),
            Some(vec![1, 3, 2])
        );
    }

    #[test]
    fn moves_a_block_and_scattered_rows_together() {
        assert_eq!(
            move_selected(&[1, 2, 3, 4], &set(&[2, 3]), Direction::Up),
            Some(vec![2, 3, 1, 4])
        );
        assert_eq!(
            move_selected(&[1, 2, 3, 4, 5], &set(&[2, 4]), Direction::Down),
            Some(vec![1, 3, 2, 5, 4])
        );
    }

    #[test]
    fn refuses_at_the_boundary() {
        assert_eq!(move_selected(&[1, 2, 3], &set(&[1]), Direction::Up), None);
        assert_eq!(move_selected(&[1, 2, 3], &set(&[3]), Direction::Down), None);
        assert_eq!(
            move_selected(&[1, 2, 3], &set(&[1, 3]), Direction::Up),
            None
        );
    }

    #[test]
    fn refuses_empty_stale_and_single() {
        assert_eq!(move_selected(&[1, 2], &set(&[]), Direction::Up), None);
        assert_eq!(move_selected(&[1, 2], &set(&[9]), Direction::Up), None);
        assert_eq!(move_selected(&[1], &set(&[1]), Direction::Down), None);
    }
}
