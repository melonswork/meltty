//! Cell metrics: the pixel grid the terminal is drawn on.

use crate::face::FaceMetrics;

/// Size and vertical layout of one terminal cell, in physical pixels.
///
/// All positions are measured from the top edge of the cell, downwards, and
/// are integers so the grid and every decoration are pixel aligned.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct CellMetrics {
    /// Width of a cell.
    pub cell_width: u32,
    /// Height of a cell (one line).
    pub cell_height: u32,
    /// Distance from the top of the cell to the text baseline.
    pub baseline: u32,
    /// Top edge of a single underline.
    pub underline_position: u32,
    /// Thickness of an underline stroke (at least 1).
    pub underline_thickness: u32,
    /// Top edge of the strikethrough stroke.
    pub strikeout_position: u32,
    /// Thickness of the strikethrough stroke (at least 1).
    pub strikeout_thickness: u32,
    /// Thickness of light box-drawing lines (at least 1); heavy lines are
    /// twice as thick. Also a good width for cursors and split borders.
    pub box_thickness: u32,
    /// Font size: pixels per em.
    pub font_size: f32,
    /// The primary font's ascent above the baseline, unrounded.
    pub ascent: f32,
    /// The primary font's descent below the baseline (positive), unrounded.
    pub descent: f32,
    /// The primary font's advance width, unrounded. The cell width is this
    /// times the configured cell width factor, rounded.
    pub advance: f32,
}

impl CellMetrics {
    /// Computes cell metrics for a face at `font_size` px per em.
    /// `advance` is the face's cell advance in font units.
    pub(crate) fn compute(
        face: &FaceMetrics,
        advance: f32,
        font_size: f32,
        line_height: f32,
        cell_width: f32,
    ) -> CellMetrics {
        let s = font_size / face.units_per_em.max(1.0);
        let mut ascent = face.ascent * s;
        let mut descent = face.descent * s;
        // Broken fonts: keep the line box sane.
        if !(ascent.is_finite() && ascent > 0.0) {
            ascent = font_size * 0.8;
        }
        if !(descent.is_finite() && descent >= 0.0) {
            descent = font_size * 0.2;
        }
        let leading = (face.leading * s).clamp(0.0, font_size);
        let mut advance_px = advance * s;
        if !(advance_px.is_finite() && advance_px > 0.0) {
            advance_px = font_size * 0.6;
        }

        let cell_w = (advance_px * cell_width).round().max(1.0) as u32;
        let natural = ascent + descent + leading;
        let cell_h = (natural * line_height).round().max(1.0) as u32;
        // Extra space (line gap, line height factor) is split evenly above
        // and below the text.
        let extra = cell_h as f32 - (ascent + descent);
        let baseline = (ascent + extra / 2.0).round().clamp(1.0, cell_h as f32) as u32;

        let min_thickness = (font_size / 14.0).round().max(1.0);
        let underline_thickness = if face.underline_thickness > 0.0 {
            (face.underline_thickness * s).round().max(1.0)
        } else {
            min_thickness
        } as u32;
        let underline_offset = if face.underline_position != 0.0 {
            face.underline_position * s
        } else {
            -(descent / 3.0).max(1.0)
        };
        // The stroke must stay inside the cell and below the baseline.
        let underline_position = (baseline as f32 - underline_offset.round())
            .max(baseline as f32 + 1.0)
            .min(cell_h.saturating_sub(underline_thickness) as f32)
            .max(0.0) as u32;

        let strikeout_thickness = if face.strikeout_thickness > 0.0 {
            (face.strikeout_thickness * s).round().max(1.0) as u32
        } else {
            underline_thickness
        };
        let strikeout_offset = if face.strikeout_position > 0.0 {
            face.strikeout_position * s
        } else if face.x_height > 0.0 {
            // Centre of the stroke at half the x-height.
            face.x_height * s / 2.0 + strikeout_thickness as f32 / 2.0
        } else {
            ascent * 0.35
        };
        let strikeout_position = (baseline as f32 - strikeout_offset.round())
            .clamp(0.0, cell_h.saturating_sub(strikeout_thickness) as f32)
            as u32;

        // About the stem width of a regular monospace face; never more than
        // a third of the cell so double lines keep their gap.
        let box_thickness =
            ((font_size / 13.0).round() as u32).clamp(1, (cell_w.min(cell_h) / 5).max(1));

        CellMetrics {
            cell_width: cell_w,
            cell_height: cell_h,
            baseline,
            underline_position,
            underline_thickness,
            strikeout_position,
            strikeout_thickness,
            box_thickness,
            font_size,
            ascent,
            descent,
            advance: advance_px,
        }
    }

    /// The metrics scaled by an integer or fractional factor, as used for
    /// the kitty text sizing protocol. Cell sizes are rounded.
    pub fn scaled(&self, scale: f32) -> CellMetrics {
        if scale == 1.0 {
            return *self;
        }
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let px = |v: u32| (v as f32 * scale).round() as u32;
        let cell_height = px(self.cell_height).max(1);
        let thickness = |v: u32| px(v).max(1);
        CellMetrics {
            cell_width: px(self.cell_width).max(1),
            cell_height,
            baseline: px(self.baseline).clamp(1, cell_height),
            underline_position: px(self.underline_position),
            underline_thickness: thickness(self.underline_thickness),
            strikeout_position: px(self.strikeout_position),
            strikeout_thickness: thickness(self.strikeout_thickness),
            box_thickness: thickness(self.box_thickness),
            font_size: self.font_size * scale,
            ascent: self.ascent * scale,
            descent: self.descent * scale,
            advance: self.advance * scale,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Roughly Menlo: 2048 upem, ascent 1901, descent 483, advance 1233.
    fn menlo() -> FaceMetrics {
        FaceMetrics {
            units_per_em: 2048.0,
            ascent: 1901.0,
            descent: 483.0,
            leading: 0.0,
            x_height: 1120.0,
            cap_height: 1493.0,
            underline_position: -154.0,
            underline_thickness: 102.0,
            strikeout_position: 573.0,
            strikeout_thickness: 102.0,
        }
    }

    #[test]
    fn integer_cells_from_font_metrics() {
        let m = CellMetrics::compute(&menlo(), 1233.0, 26.0, 1.0, 1.0);
        assert_eq!(m.cell_width, 16); // 15.65 rounded
        assert_eq!(m.cell_height, 30); // 24.13 + 6.13
        assert_eq!(m.baseline, 24);
        assert!(m.underline_position > m.baseline);
        assert!(m.underline_position + m.underline_thickness <= m.cell_height);
        assert!(m.strikeout_position < m.baseline);
        assert!(m.underline_thickness >= 1 && m.strikeout_thickness >= 1);
        assert_eq!(m.box_thickness, 2);
        assert_eq!(
            CellMetrics::compute(&menlo(), 1233.0, 13.0, 1.0, 1.0).box_thickness,
            1
        );
    }

    #[test]
    fn line_height_and_cell_width_factors() {
        let base = CellMetrics::compute(&menlo(), 1233.0, 26.0, 1.0, 1.0);
        let m = CellMetrics::compute(&menlo(), 1233.0, 26.0, 1.2, 1.1);
        assert_eq!(m.cell_height, 36);
        assert_eq!(m.cell_width, 17);
        // Extra space is split above and below.
        assert_eq!(m.baseline, base.baseline + 3);
    }

    #[test]
    fn broken_metrics_stay_sane() {
        let broken = FaceMetrics {
            units_per_em: 0.0,
            ascent: f32::NAN,
            descent: -5.0,
            ..FaceMetrics::default()
        };
        let m = CellMetrics::compute(&broken, 0.0, 20.0, 1.0, 1.0);
        assert!(m.cell_width >= 1 && m.cell_height >= 1);
        assert!(m.baseline >= 1 && m.baseline <= m.cell_height);
        assert!(m.underline_position + m.underline_thickness <= m.cell_height);
        assert!(m.strikeout_position + m.strikeout_thickness <= m.cell_height);
        assert!(m.box_thickness >= 1);
    }

    #[test]
    fn tiny_sizes_keep_strokes_inside_the_cell() {
        for px in [1.0, 2.0, 3.0, 5.0, 7.0] {
            let m = CellMetrics::compute(&menlo(), 1233.0, px, 1.0, 1.0);
            assert!(m.underline_position + m.underline_thickness <= m.cell_height.max(1));
            assert!(m.strikeout_position + m.strikeout_thickness <= m.cell_height.max(1));
        }
    }

    #[test]
    fn scaled_metrics() {
        let m = CellMetrics::compute(&menlo(), 1233.0, 26.0, 1.0, 1.0);
        let m2 = m.scaled(2.0);
        assert_eq!(m2.cell_width, 32);
        assert_eq!(m2.cell_height, 60);
        assert_eq!(m2.baseline, 48);
        assert_eq!(m2.font_size, 52.0);
        assert_eq!(m2.box_thickness, 4);
        assert_eq!(m.scaled(1.0), m);
        assert_eq!(m.scaled(f32::NAN), m);
        let half = m.scaled(0.5);
        assert_eq!(half.cell_width, 8);
        assert_eq!(half.cell_height, 15);
    }
}
