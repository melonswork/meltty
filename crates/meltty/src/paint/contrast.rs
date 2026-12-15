//! `colors.minimum_contrast`: text colours raised to a WCAG contrast
//! ratio against their background.

use std::sync::LazyLock;

use meltty_term::Rgb;

/// Steps of the search for the smallest change that reaches the ratio.
const STEPS: u32 = 8;

/// sRGB component to linear light, for every component value.
static LINEAR: LazyLock<[f32; 256]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let c = i as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    })
});

/// WCAG 2 relative luminance, 0 (black) to 1 (white).
pub fn luminance(c: Rgb) -> f32 {
    let l = &*LINEAR;
    0.2126 * l[usize::from(c.r)] + 0.7152 * l[usize::from(c.g)] + 0.0722 * l[usize::from(c.b)]
}

/// WCAG 2 contrast ratio between colours of luminance `a` and `b`, 1 to
/// 21.
fn ratio(a: f32, b: f32) -> f32 {
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// `fg`, moved towards white or black (whichever contrasts more with `bg`)
/// just far enough to reach a contrast ratio of `min` against `bg`, or as
/// far as it goes.
pub fn ensure(fg: Rgb, bg: Rgb, min: f32) -> Rgb {
    let bg_lum = luminance(bg);
    if ratio(luminance(fg), bg_lum) >= min {
        return fg;
    }
    let (white, black) = (Rgb::new(255, 255, 255), Rgb::new(0, 0, 0));
    let target = if ratio(1.0, bg_lum) >= ratio(0.0, bg_lum) {
        white
    } else {
        black
    };
    // The contrast grows with the mix towards the target: find the least.
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..STEPS {
        let mid = (lo + hi) / 2.0;
        if ratio(luminance(fg.mix(target, mid)), bg_lum) >= min {
            hi = mid;
        } else {
            lo = mid;
        }
    }
    fg.mix(target, hi)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn contrast(a: Rgb, b: Rgb) -> f32 {
        ratio(luminance(a), luminance(b))
    }

    #[test]
    fn ratios_match_wcag() {
        let (black, white) = (Rgb::new(0, 0, 0), Rgb::new(255, 255, 255));
        assert!((contrast(black, white) - 21.0).abs() < 1e-3);
        assert!((contrast(white, white) - 1.0).abs() < 1e-6);
        assert!((contrast(Rgb::new(0x76, 0x76, 0x76), white) - 4.54).abs() < 0.01);
    }

    #[test]
    fn readable_colours_stay() {
        let fg = Rgb::new(0xd5, 0xd9, 0xe0);
        assert_eq!(ensure(fg, Rgb::new(0x16, 0x18, 0x1d), 4.5), fg);
    }

    #[test]
    fn faint_colours_are_raised_just_enough() {
        let bg = Rgb::new(0x16, 0x18, 0x1d);
        let fg = Rgb::new(0x2c, 0x31, 0x3a);
        let raised = ensure(fg, bg, 4.5);
        assert!(contrast(raised, bg) >= 4.5, "{raised:?}");
        assert!(contrast(raised, bg) < 5.0, "not further than needed");
        assert!(luminance(raised) > luminance(fg), "lighter on dark");
        let light = Rgb::new(0xfb, 0xfb, 0xfa);
        let darkened = ensure(Rgb::new(0xe7, 0xe9, 0xec), light, 4.5);
        assert!(contrast(darkened, light) >= 4.5);
        assert!(luminance(darkened) < 0.5, "darker on light");
    }

    #[test]
    fn unreachable_ratios_go_all_the_way() {
        let grey = Rgb::new(0x77, 0x77, 0x77);
        let out = ensure(grey, grey, 21.0);
        assert!(out == Rgb::new(0, 0, 0) || out == Rgb::new(255, 255, 255));
    }
}
