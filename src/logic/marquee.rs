//! When the now-playing text scrolls, and how fast.

/// Scroll speed, constant regardless of text length.
pub const MARQUEE_SPEED_PX_PER_S: f32 = 30.0;

/// Lower bound so text that barely overflows does not whip past.
pub const MARQUEE_MIN_DURATION_S: f32 = 6.0;

/// Whether text of natural width `text_width` needs to scroll inside a box
/// of `box_width`. A zero-width box has not been laid out: that counts as
/// fitting.
#[must_use]
pub fn text_overflows(text_width: f32, box_width: f32) -> bool {
    box_width > 0.0 && text_width > box_width
}

/// Duration of one loop for text of the given natural width.
#[must_use]
pub fn marquee_duration_secs(text_width: f32) -> f32 {
    MARQUEE_MIN_DURATION_S.max(text_width / MARQUEE_SPEED_PX_PER_S)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overflows_only_when_wider_than_a_laid_out_box() {
        assert!(text_overflows(300.0, 150.0));
        assert!(!text_overflows(100.0, 150.0));
        assert!(!text_overflows(150.0, 150.0));
        assert!(!text_overflows(300.0, 0.0));
    }

    #[test]
    fn duration_scales_with_width_so_the_speed_stays_constant() {
        let short = marquee_duration_secs(600.0);
        let long = marquee_duration_secs(1200.0);
        assert!((short - 600.0 / MARQUEE_SPEED_PX_PER_S).abs() < f32::EPSILON);
        assert!((long - short * 2.0).abs() < f32::EPSILON);
    }

    #[test]
    fn duration_never_goes_below_the_minimum() {
        assert!((marquee_duration_secs(10.0) - MARQUEE_MIN_DURATION_S).abs() < f32::EPSILON);
        assert!((marquee_duration_secs(0.0) - MARQUEE_MIN_DURATION_S).abs() < f32::EPSILON);
    }
}
