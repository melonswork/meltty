//! The Dock tile: the progress programs report (OSC 9;4), across all
//! windows, as a bar over the app icon.
//!
//! While there is progress the tile's content view is the app icon with
//! two rounded boxes on it near the bottom: a dark track and the filled
//! part in the state's colour. Without progress the tile goes back to the
//! plain icon. The tile is only redrawn when the picture changes (whole
//! percents), and indeterminate progress is a still segment: the Dock is
//! not redrawn for animations.

use meltty_term::Rgb;
use objc2::rc::Retained;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSApplication, NSBox, NSBoxType, NSColor, NSDockTile, NSImageView, NSTitlePosition,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};

use crate::tabs::progress::BarShape;

/// The Dock tile's progress bar.
#[derive(Debug, Default)]
pub struct Dock {
    /// What the tile shows.
    shown: Option<BarShape>,
    /// The tile's views while it shows progress.
    views: Option<TileViews>,
}

impl Dock {
    /// The plain icon.
    pub fn new() -> Dock {
        Dock::default()
    }

    /// Show `bar` over the app icon, or the plain icon for `None`. Does
    /// nothing when the picture would not change.
    pub fn show(&mut self, bar: Option<BarShape>) {
        if bar == self.shown {
            return;
        }
        // The event loop runs on the main thread; AppKit needs it.
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        self.shown = bar;
        log::debug!("dock: {bar:?}");
        match bar {
            None => {
                if let Some(views) = self.views.take() {
                    views.tile.setContentView(None);
                    views.tile.display();
                }
            }
            Some(bar) => self
                .views
                .get_or_insert_with(|| TileViews::new(mtm))
                .show(bar),
        }
    }
}

/// The views of a tile that shows progress.
#[derive(Debug)]
struct TileViews {
    tile: Retained<NSDockTile>,
    /// The app icon, holding the bar.
    _icon: Retained<NSImageView>,
    /// The bar's background: always whole, it keeps the bar apart from
    /// the icon.
    _track: Retained<NSBox>,
    /// The filled part.
    fill: Retained<NSBox>,
    /// Where the bar is on the tile.
    bar: NSRect,
}

impl TileViews {
    fn new(mtm: MainThreadMarker) -> TileViews {
        let app = NSApplication::sharedApplication(mtm);
        let tile = app.dockTile();
        let size = tile.size();
        let frame = NSRect::new(NSPoint::new(0.0, 0.0), size);
        let icon = match app.applicationIconImage() {
            Some(image) => NSImageView::imageViewWithImage(&image, mtm),
            None => NSImageView::initWithFrame(NSImageView::alloc(mtm), frame),
        };
        icon.setFrame(frame);
        // Near the bottom of the icon, like Finder's copy progress.
        let bar = NSRect::new(
            NSPoint::new(size.width * 0.12, size.height * 0.1),
            NSSize::new(size.width * 0.76, (size.height * 0.1).max(4.0)),
        );
        let track = rounded_box(
            mtm,
            bar,
            NSColor::colorWithSRGBRed_green_blue_alpha(0.0, 0.0, 0.0, 0.6),
        );
        let fill = rounded_box(
            mtm,
            bar,
            NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 1.0, 1.0, 1.0),
        );
        icon.addSubview(&track);
        icon.addSubview(&fill);
        tile.setContentView(Some(&icon));
        TileViews {
            tile,
            _icon: icon,
            _track: track,
            fill,
            bar,
        }
    }

    /// Draw `bar` and redraw the tile.
    fn show(&self, bar: BarShape) {
        let (x, width) = (self.bar.origin.x, self.bar.size.width);
        let start = x + f64::from(bar.start) * width;
        let end = x + f64::from(bar.end) * width;
        // A sliver still shows as a dot.
        let length = (end - start).max(self.bar.size.height.min(width));
        self.fill.setFrame(NSRect::new(
            NSPoint::new(start.min(x + width - length), self.bar.origin.y),
            NSSize::new(length, self.bar.size.height),
        ));
        self.fill.setHidden(bar.end <= bar.start);
        self.fill.setFillColor(&color(bar.color));
        self.tile.display();
    }
}

/// A box filled with `color`, with fully rounded ends.
fn rounded_box(mtm: MainThreadMarker, frame: NSRect, color: Retained<NSColor>) -> Retained<NSBox> {
    let b = NSBox::initWithFrame(NSBox::alloc(mtm), frame);
    b.setBoxType(NSBoxType::Custom);
    b.setTitlePosition(NSTitlePosition::NoTitle);
    b.setBorderWidth(0.0);
    b.setContentViewMargins(NSSize::new(0.0, 0.0));
    b.setCornerRadius(frame.size.height / 2.0);
    b.setFillColor(&color);
    b
}

/// An sRGB colour.
fn color(c: Rgb) -> Retained<NSColor> {
    let channel = |v: u8| f64::from(v) / 255.0;
    NSColor::colorWithSRGBRed_green_blue_alpha(channel(c.r), channel(c.g), channel(c.b), 1.0)
}
