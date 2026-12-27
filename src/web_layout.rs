//! Browser layout: fit only the toolbar and chess board, centered on a
//! black canvas.

use crate::board;
use crate::layout::{LayoutFit, LayoutMetrics, responsive_layout};
use crate::style;

/// Opaque black clear color for the browser canvas around the game surface.
pub const CANVAS_CLEAR_COLOR: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
/// CSS color matching the black browser page background.
pub const CANVAS_BG_CSS: &str = "#000";

/// The web main surface contains only the scaled board and toolbar.
pub fn web_layout_metrics() -> LayoutMetrics {
    LayoutMetrics {
        board_extent: 8.0 * board::MAX_SQUARE_PX,
        toolbar_height: style::ICON_BUTTON_PX,
        horizontal_inset: 0.0,
        vertical_inset: 0.0,
    }
}

/// Fitted toolbar+board surface centered inside the browser viewport.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WebContentLayout {
    pub fit: LayoutFit,
    /// Top-left corner in logical points.
    pub min: [f32; 2],
}

/// Compute the centered web game surface for the current viewport.
pub fn web_content_layout(viewport_width: f32, viewport_height: f32) -> WebContentLayout {
    let fit = responsive_layout(viewport_width, viewport_height, web_layout_metrics());
    let min_x = if viewport_width.is_finite() {
        ((viewport_width - fit.target_width) * 0.5).max(0.0)
    } else {
        0.0
    };
    let min_y = if viewport_height.is_finite() {
        ((viewport_height - fit.target_height) * 0.5).max(0.0)
    } else {
        0.0
    };
    WebContentLayout {
        fit,
        min: [min_x, min_y],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_metrics_contain_only_board_and_toolbar() {
        let metrics = web_layout_metrics();
        assert_eq!(metrics.board_extent, 768.0);
        assert_eq!(metrics.toolbar_height, 52.0);
        assert_eq!(metrics.horizontal_inset, 0.0);
        assert_eq!(metrics.vertical_inset, 0.0);
    }

    #[test]
    fn baseline_viewport_fills_without_margins() {
        let layout = web_content_layout(768.0, 820.0);
        assert_eq!(layout.fit.scale, 1.0);
        assert_eq!(layout.fit.target_width, 768.0);
        assert_eq!(layout.fit.target_height, 820.0);
        assert_eq!(layout.min, [0.0, 0.0]);
    }

    #[test]
    fn wide_and_tall_viewports_center_the_surface() {
        let wide = web_content_layout(1200.0, 820.0);
        assert_eq!(wide.fit.scale, 1.0);
        assert_eq!(wide.fit.target_width, 768.0);
        assert_eq!(wide.fit.target_height, 820.0);
        assert_eq!(wide.min, [216.0, 0.0]);

        let tall = web_content_layout(768.0, 1200.0);
        assert_eq!(tall.fit.scale, 1.0);
        assert_eq!(tall.min, [0.0, 190.0]);
    }

    #[test]
    fn small_viewport_scales_toolbar_and_board_together() {
        let layout = web_content_layout(400.0, 800.0);
        assert!(layout.fit.scale < 1.0);
        assert!((layout.fit.target_width - 400.0).abs() < 0.01);
        assert!(layout.fit.target_height < 800.0);
        assert!(layout.min[1] > 0.0);
    }

    #[test]
    fn black_canvas_constants_are_opaque() {
        assert_eq!(CANVAS_CLEAR_COLOR, [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(CANVAS_BG_CSS, "#000");
    }
}
