pub(in crate::collection) const GAP: f32 = 6.;
pub(super) const DRAG_SPACE: f32 = 48.;

/// The widths already include each control's internal padding and gaps.
pub(super) fn visible_count(enabled: bool, lane: f32, chips: f32, widths: &[f32]) -> usize {
    if !enabled {
        return 0;
    }
    let mut remaining = (lane - chips - DRAG_SPACE).max(0.);
    widths
        .iter()
        .take_while(|width| {
            let need = **width + GAP;
            if need > remaining {
                return false;
            }
            remaining -= need;
            true
        })
        .count()
}

pub(super) fn fit(enabled: bool, lane: f32, widths: &[f32], chips: impl Fn(usize) -> f32) -> usize {
    let mut shown = if enabled { widths.len() } else { 0 };
    loop {
        let next = visible_count(enabled, lane, chips(shown), widths);
        if next >= shown {
            return shown;
        }
        shown = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_thresholds_preserve_priority_and_never_overflow() {
        for widths in [[166., 120., 32., 135., 156.], [260., 183., 32., 245., 192.]] {
            for chips in [0., 87., 452.] {
                let mut threshold = DRAG_SPACE + chips;
                for count in 1..=widths.len() {
                    threshold += widths[count - 1] + GAP;
                    assert_eq!(visible_count(true, threshold - 0.25, chips, &widths), count - 1);
                    assert_eq!(visible_count(true, threshold, chips, &widths), count);
                }
                for lane in 0..1800 {
                    let lane = lane as f32;
                    let count = visible_count(true, lane, chips, &widths);
                    let used = widths[..count].iter().map(|w| w + GAP).sum::<f32>();
                    assert!(used <= (lane - chips - DRAG_SPACE).max(0.));
                }
            }
        }
    }

    #[test]
    fn a_control_that_fits_takes_its_chips_place_and_gives_it_back_when_it_does_not() {
        let widths = [100., 80., 26.];
        let chips = |shown: usize| if shown >= 2 { 0. } else { 40. };
        let two = DRAG_SPACE + (100. + GAP) + (80. + GAP);
        assert_eq!(fit(true, two, &widths, chips), 2);
        assert_eq!(fit(true, two - 1., &widths, chips), 1);
        assert_eq!(fit(true, DRAG_SPACE + 40. + 100. + GAP - 1., &widths, chips), 0);
        assert_eq!(fit(false, 4000., &widths, chips), 0);
        assert_eq!(fit(true, 4000., &widths, chips), 3);
    }
}
