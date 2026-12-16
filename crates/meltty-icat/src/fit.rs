//! How big an image is shown: pixels on screen and the cells they cover.

use crate::kitty::MAX_DIMENSION;

/// What the size of an image must be, all in pixels.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SizeRequest {
    /// The width the image must have (`imgcat -W`).
    pub width: Option<u32>,
    /// The height the image must have (`imgcat -H`).
    pub height: Option<u32>,
    /// The image is never wider than this.
    pub max_width: Option<u32>,
    /// The image is never taller than this.
    pub max_height: Option<u32>,
    /// Enlarge images smaller than the maximum to it (aspect kept).
    pub scale_up: bool,
    /// With both `width` and `height`: take exactly that size, whatever
    /// the aspect ratio (`imgcat -s`).
    pub stretch: bool,
}

/// The size, in pixels, of an image of `size` pixels shown as `req`
/// asks: aspect ratio kept unless stretched, never larger than the
/// maximum, at least one pixel, and at most [`MAX_DIMENSION`] each way
/// (what terminals accept).
pub fn fit(size: (u32, u32), req: &SizeRequest) -> (u32, u32) {
    let (w, h) = (f64::from(size.0.max(1)), f64::from(size.1.max(1)));
    let limit = |v: Option<u32>| v.map_or(f64::INFINITY, |v| f64::from(v.max(1)));
    let (max_w, max_h) = (limit(req.max_width), limit(req.max_height));
    let cap = f64::from(MAX_DIMENSION);
    if req.stretch
        && let (Some(width), Some(height)) = (req.width, req.height)
    {
        let dw = f64::from(width.max(1)).min(max_w).min(cap);
        let dh = f64::from(height.max(1)).min(max_h).min(cap);
        return (dw as u32, dh as u32);
    }
    let mut scale = match (req.width, req.height) {
        (Some(width), Some(height)) => {
            (f64::from(width.max(1)) / w).min(f64::from(height.max(1)) / h)
        }
        (Some(width), None) => f64::from(width.max(1)) / w,
        (None, Some(height)) => f64::from(height.max(1)) / h,
        (None, None) if req.scale_up => f64::INFINITY,
        (None, None) => 1.0,
    };
    scale = scale.min(max_w / w).min(max_h / h);
    if !scale.is_finite() {
        // Scaling up with nothing to fill.
        scale = 1.0;
    }
    scale = scale.min(cap / w).min(cap / h);
    let dim = |v: f64| ((v * scale).round() as u32).clamp(1, MAX_DIMENSION);
    (dim(w), dim(h))
}

/// The cells `pixels` cover with cells of `cell` pixels (rounded up).
pub fn cells(pixels: (u32, u32), cell: (u32, u32)) -> (u32, u32) {
    (
        pixels.0.div_ceil(cell.0.max(1)).max(1),
        pixels.1.div_ceil(cell.1.max(1)).max(1),
    )
}

/// A size as `imgcat -W` and `-H` give it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Dimension {
    /// The image's own size (`auto`).
    Auto,
    /// Character cells (`N`).
    Cells(u32),
    /// Pixels (`Npx`).
    Pixels(u32),
    /// Percent of the window (`N%`).
    Percent(f64),
}

impl Dimension {
    /// Parse `N`, `Npx`, `N%` or `auto`.
    pub fn parse(s: &str) -> Option<Dimension> {
        let s = s.trim();
        if s.eq_ignore_ascii_case("auto") {
            return Some(Dimension::Auto);
        }
        let number = |n: &str| n.parse::<u32>().ok().filter(|&n| n > 0 && n <= 100_000);
        if let Some(n) = s.strip_suffix("px") {
            return number(n).map(Dimension::Pixels);
        }
        if let Some(n) = s.strip_suffix('%') {
            let p = n.parse::<f64>().ok()?;
            return (p.is_finite() && p > 0.0 && p <= 1000.0).then_some(Dimension::Percent(p));
        }
        number(s).map(Dimension::Cells)
    }

    /// In pixels, for cells of `cell` pixels in a window `window` pixels
    /// long (in this direction); `None` for `auto`.
    pub fn pixels(self, cell: u32, window: u32) -> Option<u32> {
        match self {
            Dimension::Auto => None,
            Dimension::Cells(n) => Some(n.saturating_mul(cell.max(1))),
            Dimension::Pixels(n) => Some(n),
            Dimension::Percent(p) => Some((f64::from(window) * p / 100.0).round().max(1.0) as u32),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req() -> SizeRequest {
        SizeRequest::default()
    }

    #[test]
    fn natural_size_by_default() {
        assert_eq!(fit((300, 200), &req()), (300, 200));
    }

    #[test]
    fn shrinks_to_the_maximum_keeping_the_aspect() {
        let r = SizeRequest {
            max_width: Some(150),
            ..req()
        };
        assert_eq!(fit((300, 200), &r), (150, 100));
        assert_eq!(fit((100, 50), &r), (100, 50), "never enlarged");
        let r = SizeRequest {
            max_width: Some(1000),
            max_height: Some(50),
            ..req()
        };
        assert_eq!(fit((300, 200), &r), (75, 50));
    }

    #[test]
    fn scale_up_fills_the_box() {
        let r = SizeRequest {
            max_width: Some(400),
            max_height: Some(400),
            scale_up: true,
            ..req()
        };
        assert_eq!(fit((100, 50), &r), (400, 200));
        let r = SizeRequest {
            scale_up: true,
            ..req()
        };
        assert_eq!(fit((100, 50), &r), (100, 50), "nothing to fill");
    }

    #[test]
    fn requested_width_or_height() {
        let r = SizeRequest {
            width: Some(600),
            ..req()
        };
        assert_eq!(fit((300, 200), &r), (600, 400), "enlarged when asked");
        let r = SizeRequest {
            height: Some(100),
            ..req()
        };
        assert_eq!(fit((300, 200), &r), (150, 100));
        let r = SizeRequest {
            width: Some(100),
            height: Some(100),
            ..req()
        };
        assert_eq!(fit((300, 200), &r), (100, 67), "fits inside both");
        let r = SizeRequest {
            width: Some(600),
            max_width: Some(400),
            ..req()
        };
        assert_eq!(fit((300, 200), &r), (400, 267), "the window still limits");
    }

    #[test]
    fn stretch_ignores_the_aspect() {
        let r = SizeRequest {
            width: Some(100),
            height: Some(100),
            stretch: true,
            ..req()
        };
        assert_eq!(fit((300, 200), &r), (100, 100));
        let r = SizeRequest {
            width: Some(100),
            stretch: true,
            ..req()
        };
        assert_eq!(fit((300, 200), &r), (100, 67), "needs both");
    }

    #[test]
    fn never_past_the_protocol_limit_or_below_a_pixel() {
        assert_eq!(fit((40_000, 20_000), &req()), (10_000, 5_000));
        assert_eq!(fit((0, 0), &req()), (1, 1));
        let r = SizeRequest {
            max_width: Some(10),
            ..req()
        };
        assert_eq!(fit((10_000, 1), &r), (10, 1));
    }

    #[test]
    fn cells_round_up() {
        assert_eq!(cells((101, 40), (10, 20)), (11, 2));
        assert_eq!(cells((1, 1), (10, 20)), (1, 1));
        assert_eq!(cells((5, 5), (0, 0)), (5, 5));
    }

    #[test]
    fn dimensions() {
        assert_eq!(Dimension::parse("auto"), Some(Dimension::Auto));
        assert_eq!(Dimension::parse("40"), Some(Dimension::Cells(40)));
        assert_eq!(Dimension::parse("250px"), Some(Dimension::Pixels(250)));
        assert_eq!(Dimension::parse("50%"), Some(Dimension::Percent(50.0)));
        for bad in ["", "px", "-3", "0", "1e9", "x%", "nan%", "12pt"] {
            assert_eq!(Dimension::parse(bad), None, "{bad}");
        }
        assert_eq!(Dimension::Cells(3).pixels(10, 800), Some(30));
        assert_eq!(Dimension::Percent(50.0).pixels(10, 801), Some(401));
        assert_eq!(Dimension::Auto.pixels(10, 800), None);
    }
}
