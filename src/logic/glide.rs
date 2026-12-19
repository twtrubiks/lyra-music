//! Easing for the lyrics panel as it brings a line to the centre.

/// How long one glide takes.
pub const GLIDE_SECS: f32 = 0.35;

/// How far along a glide is, `elapsed_secs` after it began: quick at first,
/// settling at the end. Runs from 0 to 1 and stays at 1 afterwards.
pub fn glide_progress(elapsed_secs: f32) -> f32 {
    let t = (elapsed_secs / GLIDE_SECS).clamp(0., 1.);
    1. - (1. - t).powi(3)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_glide_starts_at_zero_and_ends_at_one() {
        assert!(glide_progress(0.).abs() < f32::EPSILON);
        assert!((glide_progress(GLIDE_SECS) - 1.).abs() < f32::EPSILON);
        assert!((glide_progress(GLIDE_SECS * 10.) - 1.).abs() < f32::EPSILON);
        assert!(glide_progress(-1.).abs() < f32::EPSILON);
    }

    #[test]
    fn a_glide_only_moves_forward_and_slows_down() {
        let quarter = glide_progress(GLIDE_SECS * 0.25);
        let half = glide_progress(GLIDE_SECS * 0.5);
        let most = glide_progress(GLIDE_SECS * 0.75);
        assert!(quarter < half && half < most);
        assert!(quarter > most - half);
    }
}
