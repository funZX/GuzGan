//! Pure responsive layout measurements shared by the GUI and headless tests.

/// Keep the board usable at small sizes without allowing unbounded growth.
const MIN_SCALE: f32 = 0.5;
const MAX_SCALE: f32 = 1.5;
/// Bound malformed metrics before arithmetic can produce enormous targets.
const MAX_METRIC: f32 = 8_192.0;

/// Baseline layout dimensions, in logical points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LayoutMetrics {
    /// One side of the square board.
    pub board_extent: f32,
    /// The toolbar height, which scales with the board.
    pub toolbar_height: f32,
    /// Fixed horizontal window/panel space outside the content.
    pub horizontal_inset: f32,
    /// Fixed vertical window/panel space outside the content.
    pub vertical_inset: f32,
}

/// A responsive scale and the corresponding content-fit viewport target.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LayoutFit {
    /// Bounded multiplier applied to board and toolbar baseline metrics.
    pub scale: f32,
    /// One side of the square board at the calculated scale.
    pub board_extent: f32,
    /// Scaled toolbar height.
    pub toolbar_height: f32,
    /// Viewport size that snugly contains the scaled layout.
    pub target_width: f32,
    /// Viewport size that snugly contains the scaled layout.
    pub target_height: f32,
}

/// Derive a bounded layout scale and content-fit target from the viewport.
///
/// The smaller of the horizontal and vertical fit scales wins, preserving
/// the board's square geometry even when the viewport has a mismatched aspect
/// ratio. Invalid viewport values act as zero available space; invalid metric
/// values use safe baseline defaults.
pub(crate) fn responsive_layout(
    viewport_width: f32,
    viewport_height: f32,
    metrics: LayoutMetrics,
) -> LayoutFit {
    let metrics = sanitized_metrics(metrics);
    let width = finite_nonnegative(viewport_width);
    let height = finite_nonnegative(viewport_height);
    let horizontal_fit =
        (width - metrics.horizontal_inset).max(0.0) / metrics.board_extent;
    let vertical_fit = (height - metrics.vertical_inset).max(0.0)
        / (metrics.board_extent + metrics.toolbar_height);
    let scale = horizontal_fit
        .min(vertical_fit)
        .clamp(MIN_SCALE, MAX_SCALE);
    let board_extent = metrics.board_extent * scale;
    let toolbar_height = metrics.toolbar_height * scale;

    LayoutFit {
        scale,
        board_extent,
        toolbar_height,
        target_width: board_extent + metrics.horizontal_inset,
        target_height: board_extent + toolbar_height + metrics.vertical_inset,
    }
}

fn sanitized_metrics(metrics: LayoutMetrics) -> LayoutMetrics {
    LayoutMetrics {
        board_extent: finite_positive(metrics.board_extent, 768.0),
        toolbar_height: finite_positive(metrics.toolbar_height, 52.0),
        horizontal_inset: finite_nonnegative(metrics.horizontal_inset).min(MAX_METRIC),
        vertical_inset: finite_nonnegative(metrics.vertical_inset).min(MAX_METRIC),
    }
}

fn finite_nonnegative(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, MAX_METRIC)
    } else {
        0.0
    }
}

fn finite_positive(value: f32, fallback: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value.min(MAX_METRIC)
    } else {
        fallback
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASELINE: LayoutMetrics = LayoutMetrics {
        board_extent: 768.0,
        toolbar_height: 52.0,
        horizontal_inset: 16.0,
        vertical_inset: 40.0,
    };

    fn assert_valid_fit(fit: LayoutFit) {
        assert!(fit.scale.is_finite() && (MIN_SCALE..=MAX_SCALE).contains(&fit.scale));
        assert!(fit.board_extent.is_finite() && fit.board_extent > 0.0);
        assert!(fit.toolbar_height.is_finite() && fit.toolbar_height > 0.0);
        assert!(fit.target_width.is_finite() && fit.target_width > 0.0);
        assert!(fit.target_height.is_finite() && fit.target_height > 0.0);
    }

    #[test]
    fn baseline_viewport_keeps_baseline_scale_and_target() {
        let fit = responsive_layout(784.0, 860.0, BASELINE);

        assert_eq!(fit.scale, 1.0);
        assert_eq!(fit.board_extent, 768.0);
        assert_eq!(fit.toolbar_height, 52.0);
        assert_eq!((fit.target_width, fit.target_height), (784.0, 860.0));
    }

    #[test]
    fn smaller_and_larger_viewports_scale_content_together() {
        let smaller = responsive_layout(400.0, 450.0, BASELINE);
        let larger = responsive_layout(1_200.0, 1_200.0, BASELINE);

        assert_eq!(smaller.scale, 0.5);
        assert_eq!(smaller.board_extent, 384.0);
        assert_eq!(smaller.toolbar_height, 26.0);
        assert_eq!((smaller.target_width, smaller.target_height), (400.0, 450.0));
        assert!(larger.scale > 1.0 && larger.scale < MAX_SCALE);
        assert_eq!(larger.board_extent / 768.0, larger.toolbar_height / 52.0);
        assert_valid_fit(smaller);
        assert_valid_fit(larger);
    }

    #[test]
    fn scale_is_clamped_at_minimum_and_maximum() {
        let tiny = responsive_layout(1.0, 1.0, BASELINE);
        let huge = responsive_layout(f32::MAX, f32::MAX, BASELINE);

        assert_eq!(tiny.scale, MIN_SCALE);
        assert_eq!(huge.scale, MAX_SCALE);
        assert_valid_fit(tiny);
        assert_valid_fit(huge);
    }

    #[test]
    fn mismatched_viewports_fit_the_limiting_axis_and_keep_board_square() {
        let wide = responsive_layout(1_500.0, 500.0, BASELINE);
        let tall = responsive_layout(500.0, 1_500.0, BASELINE);

        assert!(wide.scale < 1.0);
        assert!(tall.scale < 1.0);
        assert_eq!(wide.board_extent, wide.scale * BASELINE.board_extent);
        assert_eq!(tall.board_extent, tall.scale * BASELINE.board_extent);
        assert!(wide.target_height <= 500.0 + 0.01);
        assert!(tall.target_width <= 500.0 + 0.01);
        assert_valid_fit(wide);
        assert_valid_fit(tall);
    }

    #[test]
    fn fitted_target_is_stable_when_recalculated() {
        for (width, height) in [
            (784.0, 860.0),
            (627.2, 688.0),
            (1_200.0, 1_200.0),
            (1.0, 1.0),
        ] {
            let first = responsive_layout(width, height, BASELINE);
            let settled =
                responsive_layout(first.target_width, first.target_height, BASELINE);

            assert!((settled.scale - first.scale).abs() <= f32::EPSILON * 4.0);
            assert!(
                (settled.target_width - first.target_width).abs() <= f32::EPSILON * 4.0
            );
            assert!(
                (settled.target_height - first.target_height).abs() <= f32::EPSILON * 4.0
            );
        }
    }

    #[test]
    fn invalid_viewport_and_metrics_still_return_bounded_positive_targets() {
        let fit = responsive_layout(
            f32::NAN,
            f32::INFINITY,
            LayoutMetrics {
                board_extent: f32::NAN,
                toolbar_height: -1.0,
                horizontal_inset: f32::INFINITY,
                vertical_inset: 0.0,
            },
        );

        assert_eq!(fit.scale, MIN_SCALE);
        assert_valid_fit(fit);
    }
}
