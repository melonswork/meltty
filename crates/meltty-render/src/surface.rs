//! Window surfaces: rendering into a window and presenting.

use std::fmt;

use crate::frame::{FrameResources, TargetView};
use crate::{FrameStatus, RenderError, Renderer, RendererOptions, Scene};

/// When finished frames are shown.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PresentMode {
    /// Wait for the display's vertical blank: no tearing, frames paced to
    /// the display. Supported everywhere.
    #[default]
    Vsync,
    /// Lower latency without tearing where the platform has it (Vulkan
    /// mailbox: the newest finished frame replaces a queued one), else
    /// [`Vsync`](Self::Vsync). Pair with
    /// [`SurfaceOptions::max_frame_latency`] `1` for the lowest latency
    /// with vsync on macOS.
    LowLatency,
    /// Present at once, possibly tearing, where supported (Metal with
    /// display sync off, Vulkan, GL), else [`LowLatency`](Self::LowLatency).
    Immediate,
}

/// Settings of a window surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SurfaceOptions {
    /// When finished frames are shown.
    pub present_mode: PresentMode,
    /// How many frames may be queued for display, `1..=3` (clamped). `2`
    /// (the default) lets the CPU and the GPU work in parallel; `1` lowers
    /// input latency by a frame.
    pub max_frame_latency: u32,
    /// Whether the window should show what is behind it where the scene's
    /// clear colour (or anything drawn) is translucent. Needs a window that
    /// was created transparent and a compositor that supports it; see
    /// [`WindowSurface::is_transparent`] for whether it worked. Opaque
    /// surfaces draw the clear colour fully opaque.
    pub transparent: bool,
}

impl Default for SurfaceOptions {
    fn default() -> SurfaceOptions {
        SurfaceOptions {
            present_mode: PresentMode::Vsync,
            max_frame_latency: 2,
            transparent: false,
        }
    }
}

/// Creates the surface target again after the surface was lost.
type SurfaceSource = Box<dyn Fn() -> wgpu::SurfaceTarget<'static> + Send + Sync>;

/// A window the renderer draws into: the wgpu surface, its configuration
/// and the per-target GPU buffers.
///
/// Created with [`Renderer::new_with_window`] or
/// [`Renderer::create_surface`], drawn with [`Renderer::render`].
pub struct WindowSurface {
    surface: wgpu::Surface<'static>,
    source: SurfaceSource,
    caps: wgpu::SurfaceCapabilities,
    config: wgpu::SurfaceConfiguration,
    /// Format of the views drawn into: non-sRGB even when the surface
    /// texture is sRGB.
    view_format: wgpu::TextureFormat,
    options: SurfaceOptions,
    keeps_alpha: bool,
    width: u32,
    height: u32,
    needs_configure: bool,
    frame: FrameResources,
}

impl fmt::Debug for WindowSurface {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WindowSurface")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("format", &self.config.format)
            .field("view_format", &self.view_format)
            .field("present_mode", &self.config.present_mode)
            .field("alpha_mode", &self.config.alpha_mode)
            .finish_non_exhaustive()
    }
}

/// The 8-bit formats the renderer is made for.
const PREFERRED_FORMATS: [wgpu::TextureFormat; 2] = [
    wgpu::TextureFormat::Bgra8Unorm,
    wgpu::TextureFormat::Rgba8Unorm,
];

/// Picks the surface texture format and the format of the views rendered
/// into it. The renderer blends in gamma space, so it wants a non-sRGB
/// target: a non-sRGB surface format, else a non-sRGB view of an sRGB
/// surface where the platform allows views of another format. Without
/// either, the first format is used as it is (colours then blend in linear
/// space and look slightly different).
fn choose_format(
    formats: &[wgpu::TextureFormat],
    srgb_views: bool,
) -> Option<(wgpu::TextureFormat, wgpu::TextureFormat)> {
    if let Some(&format) = formats.iter().find(|f| PREFERRED_FORMATS.contains(f)) {
        return Some((format, format));
    }
    if srgb_views
        && let Some(&format) = formats
            .iter()
            .find(|f| PREFERRED_FORMATS.contains(&f.remove_srgb_suffix()))
    {
        return Some((format, format.remove_srgb_suffix()));
    }
    let &format = formats.first()?;
    log::warn!("no non-sRGB surface format among {formats:?}; colours will blend differently");
    Some((format, format))
}

/// Picks the alpha compositing mode. Returns it and whether the window
/// shows translucent pixels as translucent.
fn choose_alpha_mode(
    modes: &[wgpu::CompositeAlphaMode],
    transparent: bool,
) -> (wgpu::CompositeAlphaMode, bool) {
    use wgpu::CompositeAlphaMode as Mode;
    if transparent {
        // The renderer produces premultiplied pixels. `Inherit` leaves it to
        // the platform, which treats a transparent window's pixels as
        // premultiplied (X11 ARGB visuals, Wayland).
        for mode in [Mode::PreMultiplied, Mode::Inherit] {
            if modes.contains(&mode) {
                return (mode, true);
            }
        }
        log::info!("the surface cannot be transparent (alpha modes {modes:?})");
    }
    for mode in [Mode::Opaque, Mode::Inherit] {
        if modes.contains(&mode) {
            return (mode, false);
        }
    }
    (Mode::Auto, false)
}

/// Picks the wgpu present mode for a preference, falling back to what the
/// surface supports. Fifo is always supported.
fn choose_present_mode(modes: &[wgpu::PresentMode], mode: PresentMode) -> wgpu::PresentMode {
    use wgpu::PresentMode as Wgpu;
    let candidates: &[Wgpu] = match mode {
        PresentMode::Vsync => &[],
        PresentMode::LowLatency => &[Wgpu::Mailbox],
        PresentMode::Immediate => &[Wgpu::Immediate, Wgpu::Mailbox],
    };
    candidates
        .iter()
        .copied()
        .find(|m| modes.contains(m))
        .unwrap_or(Wgpu::Fifo)
}

/// What a surface offers on the renderer's adapter, and the formats
/// chosen from it: `(capabilities, surface format, view format)`.
fn surface_formats(
    renderer: &Renderer,
    surface: &wgpu::Surface<'static>,
) -> Result<
    (
        wgpu::SurfaceCapabilities,
        wgpu::TextureFormat,
        wgpu::TextureFormat,
    ),
    RenderError,
> {
    let caps = surface.get_capabilities(&renderer.adapter);
    let srgb_views = renderer
        .adapter
        .get_downlevel_capabilities()
        .flags
        .contains(wgpu::DownlevelFlags::SURFACE_VIEW_FORMATS);
    let (format, view_format) =
        choose_format(&caps.formats, srgb_views).ok_or(RenderError::SurfaceUnsupported)?;
    Ok((caps, format, view_format))
}

/// The view formats a surface configuration lists for `view_format`.
fn view_formats(
    format: wgpu::TextureFormat,
    view_format: wgpu::TextureFormat,
) -> Vec<wgpu::TextureFormat> {
    if view_format == format {
        vec![]
    } else {
        vec![view_format]
    }
}

impl WindowSurface {
    pub(crate) fn new(
        renderer: &mut Renderer,
        surface: wgpu::Surface<'static>,
        source: SurfaceSource,
        width: u32,
        height: u32,
        options: SurfaceOptions,
    ) -> Result<WindowSurface, RenderError> {
        let (caps, format, view_format) = surface_formats(renderer, &surface)?;
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: wgpu::SurfaceColorSpace::Auto,
            width: width.max(1),
            height: height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            view_formats: view_formats(format, view_format),
        };
        renderer.prepare_format(view_format);
        let mut target = WindowSurface {
            surface,
            source,
            caps,
            config,
            view_format,
            options,
            keeps_alpha: false,
            width,
            height,
            needs_configure: true,
            frame: renderer.new_frame_resources(),
        };
        target.apply_options();
        log::info!(
            "window surface: {format:?} (drawn as {view_format:?}), {:?}, {:?}",
            target.config.present_mode,
            target.config.alpha_mode
        );
        Ok(target)
    }

    /// Updates the configuration from the options and capabilities.
    fn apply_options(&mut self) {
        let (alpha_mode, keeps_alpha) =
            choose_alpha_mode(&self.caps.alpha_modes, self.options.transparent);
        self.config.alpha_mode = alpha_mode;
        self.keeps_alpha = keeps_alpha;
        self.config.present_mode =
            choose_present_mode(&self.caps.present_modes, self.options.present_mode);
        self.config.desired_maximum_frame_latency = self.options.max_frame_latency.clamp(1, 3);
        self.needs_configure = true;
    }

    /// Sets the size in physical pixels. Call it on every resize and every
    /// scale factor change with the window's new inner size; the surface
    /// is reconfigured before the next frame. A zero width or height
    /// (minimised window) makes [`Renderer::render`] skip frames until the
    /// size is valid again.
    pub fn resize(&mut self, width: u32, height: u32) {
        if (width, height) != (self.width, self.height) {
            self.width = width;
            self.height = height;
            self.needs_configure = true;
        }
    }

    /// The size in physical pixels.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// The options in use.
    pub fn options(&self) -> SurfaceOptions {
        self.options
    }

    /// Changes present mode, frame latency or transparency (config reload);
    /// applied before the next frame.
    pub fn set_options(&mut self, options: SurfaceOptions) {
        if options != self.options {
            self.options = options;
            self.apply_options();
        }
    }

    /// Whether translucent pixels show the desktop behind the window: the
    /// options asked for it and the platform supports it.
    pub fn is_transparent(&self) -> bool {
        self.keeps_alpha
    }

    /// The present mode in use after falling back to what is supported.
    pub fn present_mode(&self) -> wgpu::PresentMode {
        self.config.present_mode
    }

    /// The texture format frames are drawn in.
    pub fn format(&self) -> wgpu::TextureFormat {
        self.view_format
    }

    /// Configures the surface for the current size, which must not be zero.
    /// Windows larger than the GPU's texture limit are drawn at the limit;
    /// the rest of the window stays undefined (stretched by the platform).
    fn configure(&mut self, device: &wgpu::Device) {
        let max = device.limits().max_texture_dimension_2d;
        if self.width > max || self.height > max {
            log::warn!(
                "window size {}x{} exceeds the GPU limit {max}",
                self.width,
                self.height
            );
        }
        self.config.width = self.width.min(max);
        self.config.height = self.height.min(max);
        self.surface.configure(device, &self.config);
        self.needs_configure = false;
    }

    /// Moves the window to `renderer` (a new device), drawing through
    /// `surface`, made from this window by the renderer's instance. The
    /// options and size are kept; the surface is configured before the
    /// next frame.
    fn attach(
        &mut self,
        renderer: &mut Renderer,
        surface: wgpu::Surface<'static>,
    ) -> Result<(), RenderError> {
        let (caps, format, view_format) = surface_formats(renderer, &surface)?;
        // Replacing the surface drops the old one, made for the old device.
        self.surface = surface;
        self.caps = caps;
        self.config.format = format;
        self.config.view_formats = view_formats(format, view_format);
        self.view_format = view_format;
        renderer.prepare_format(view_format);
        self.frame = renderer.new_frame_resources();
        self.apply_options();
        Ok(())
    }

    /// Creates the surface again after it was lost.
    fn recreate(&mut self, renderer: &Renderer) -> Result<(), RenderError> {
        log::warn!("window surface lost, recreating it");
        self.surface = renderer.instance.create_surface((self.source)())?;
        self.caps = self.surface.get_capabilities(&renderer.adapter);
        if !self.caps.formats.contains(&self.config.format) {
            return Err(RenderError::SurfaceUnsupported);
        }
        self.apply_options();
        self.configure(&renderer.device);
        Ok(())
    }
}

impl Renderer {
    /// Creates the renderer together with the surface of its first window,
    /// so that the GPU adapter is chosen to present to it. `window` is
    /// anything wgpu can make a surface from that can be cloned, such as
    /// an `Arc<winit::window::Window>`; it is kept to recreate the surface
    /// if the platform loses it. `width` and `height` are the window's
    /// inner size in physical pixels.
    ///
    /// With winit, pass options with
    /// [`RendererOptions::with_display_handle`] set to the event loop's
    /// display, so the OpenGL fallback can present on Wayland. On macOS
    /// this must be called on the main thread.
    pub fn new_with_window<W>(
        options: RendererOptions,
        window: W,
        width: u32,
        height: u32,
        surface_options: SurfaceOptions,
    ) -> Result<(Renderer, WindowSurface), RenderError>
    where
        W: wgpu::WindowHandle + wgpu::rwh::HasDisplayHandle + Clone + 'static,
    {
        let source = surface_source(window);
        let (mut renderer, surface) = Renderer::create(&options, |instance| {
            Ok(Some(instance.create_surface(source())?))
        })?;
        // `create` returns the surface the closure made.
        let surface = surface.ok_or(RenderError::SurfaceUnsupported)?;
        let target = WindowSurface::new(
            &mut renderer,
            surface,
            source,
            width,
            height,
            surface_options,
        )?;
        Ok((renderer, target))
    }

    /// Creates the surface of another window, see
    /// [`Renderer::new_with_window`].
    pub fn create_surface<W>(
        &mut self,
        window: W,
        width: u32,
        height: u32,
        options: SurfaceOptions,
    ) -> Result<WindowSurface, RenderError>
    where
        W: wgpu::WindowHandle + wgpu::rwh::HasDisplayHandle + Clone + 'static,
    {
        let source = surface_source(window);
        let surface = self.instance.create_surface(source())?;
        WindowSurface::new(self, surface, source, width, height, options)
    }

    /// Recovers from the loss of the GPU device
    /// ([`Renderer::is_device_lost`], [`RenderError::DeviceLost`]): creates
    /// a new device, on whichever adapter now presents to the first of
    /// `surfaces`, with new pipelines, glyph atlas and image cache, and
    /// moves `surfaces` (every window drawn with this renderer) to it.
    ///
    /// `options` are used as by [`Renderer::new_with_window`]; the text
    /// rendering and image budget set since carry over. Glyphs cached
    /// before are gone (the atlas generation moves on, so scenes built
    /// before draw as [`FrameStatus::StaleGlyphs`]); images are uploaded
    /// again by [`Renderer::image`] when drawn. Offscreen targets must be
    /// created again.
    ///
    /// On error the renderer is left as it was (still lost): try again
    /// later, with every surface.
    pub fn recover(
        &mut self,
        options: RendererOptions,
        surfaces: &mut [&mut WindowSurface],
    ) -> Result<(), RenderError> {
        let first = surfaces.first().map(|s| &s.source);
        let (mut renderer, mut surface) = Renderer::create(&options, |instance| match first {
            Some(source) => Ok(Some(instance.create_surface(source())?)),
            None => Ok(None),
        })?;
        renderer.carry_over(self);
        for target in surfaces.iter_mut() {
            let surface = match surface.take() {
                Some(surface) => surface,
                None => renderer.instance.create_surface((target.source)())?,
            };
            target.attach(&mut renderer, surface)?;
        }
        *self = renderer;
        Ok(())
    }

    /// Draws `scene` into the window and presents it.
    ///
    /// Reconfigures the surface first if it was resized or its options
    /// changed, and retries once if the surface turns out to be outdated or
    /// lost. Returns [`FrameStatus::Skipped`] without drawing while the
    /// window has no area or is occluded (draw again on the next redraw
    /// request), and [`FrameStatus::Retry`] when the GPU timed out or the
    /// surface was still outdated after the retry (draw again a little
    /// later).
    ///
    /// With winit, call `Window::pre_present_notify` just before this.
    pub fn render(
        &mut self,
        surface: &mut WindowSurface,
        scene: &Scene,
    ) -> Result<FrameStatus, RenderError> {
        if self.is_device_lost() {
            return Err(RenderError::DeviceLost);
        }
        if surface.width == 0 || surface.height == 0 {
            return Ok(FrameStatus::Skipped);
        }
        if surface.needs_configure {
            surface.configure(&self.device);
        }
        for _ in 0..2 {
            let texture = match surface.surface.get_current_texture() {
                wgpu::CurrentSurfaceTexture::Success(texture) => texture,
                wgpu::CurrentSurfaceTexture::Suboptimal(texture) => {
                    // Usable; configure for the new conditions next frame.
                    surface.needs_configure = true;
                    texture
                }
                wgpu::CurrentSurfaceTexture::Occluded => return Ok(FrameStatus::Skipped),
                wgpu::CurrentSurfaceTexture::Timeout => return Ok(FrameStatus::Retry),
                wgpu::CurrentSurfaceTexture::Outdated => {
                    surface.configure(&self.device);
                    continue;
                }
                wgpu::CurrentSurfaceTexture::Lost => {
                    surface.recreate(self)?;
                    continue;
                }
                // The device was lost while acquiring the frame.
                wgpu::CurrentSurfaceTexture::Validation if self.is_device_lost() => {
                    return Err(RenderError::DeviceLost);
                }
                wgpu::CurrentSurfaceTexture::Validation => {
                    return Err(RenderError::Surface(
                        self.last_error()
                            .unwrap_or_else(|| "acquiring a frame failed validation".into()),
                    ));
                }
            };
            let view = texture.texture.create_view(&wgpu::TextureViewDescriptor {
                format: Some(surface.view_format),
                ..Default::default()
            });
            let target = TargetView {
                view: &view,
                width: surface.config.width,
                height: surface.config.height,
                keeps_alpha: surface.keeps_alpha,
            };
            let status = self.draw(&mut surface.frame, &target, surface.view_format, scene)?;
            self.queue.present(texture);
            return Ok(status);
        }
        Ok(FrameStatus::Retry)
    }
}

fn surface_source<W>(window: W) -> SurfaceSource
where
    W: wgpu::WindowHandle + wgpu::rwh::HasDisplayHandle + Clone + 'static,
{
    Box::new(move || wgpu::SurfaceTarget::from(window.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use wgpu::CompositeAlphaMode as Alpha;
    use wgpu::TextureFormat as F;

    #[test]
    fn prefers_non_srgb_eight_bit_formats() {
        let metal = [F::Bgra8Unorm, F::Bgra8UnormSrgb, F::Rgba16Float];
        assert_eq!(
            choose_format(&metal, true),
            Some((F::Bgra8Unorm, F::Bgra8Unorm))
        );
        let srgb_first = [F::Bgra8UnormSrgb, F::Rgba8Unorm];
        assert_eq!(
            choose_format(&srgb_first, true),
            Some((F::Rgba8Unorm, F::Rgba8Unorm))
        );
    }

    #[test]
    fn srgb_only_surfaces_get_a_non_srgb_view_if_possible() {
        let srgb = [F::Bgra8UnormSrgb];
        assert_eq!(
            choose_format(&srgb, true),
            Some((F::Bgra8UnormSrgb, F::Bgra8Unorm))
        );
        assert_eq!(
            choose_format(&srgb, false),
            Some((F::Bgra8UnormSrgb, F::Bgra8UnormSrgb))
        );
        assert_eq!(choose_format(&[], true), None);
    }

    #[test]
    fn transparency_uses_premultiplied_or_inherited_alpha() {
        let metal = [Alpha::Opaque, Alpha::PreMultiplied];
        assert_eq!(
            choose_alpha_mode(&metal, true),
            (Alpha::PreMultiplied, true)
        );
        assert_eq!(choose_alpha_mode(&metal, false), (Alpha::Opaque, false));
        let x11 = [Alpha::Opaque, Alpha::Inherit];
        assert_eq!(choose_alpha_mode(&x11, true), (Alpha::Inherit, true));
        // Post-multiplied compositing would darken our premultiplied
        // pixels, and GL often only has opaque.
        let gl = [Alpha::Opaque, Alpha::PostMultiplied];
        assert_eq!(choose_alpha_mode(&gl, true), (Alpha::Opaque, false));
        assert_eq!(
            choose_alpha_mode(&[Alpha::Inherit], false),
            (Alpha::Inherit, false)
        );
    }

    #[test]
    fn present_modes_fall_back_to_fifo() {
        use wgpu::PresentMode as P;
        let metal = [P::Fifo, P::Immediate];
        assert_eq!(choose_present_mode(&metal, PresentMode::Vsync), P::Fifo);
        assert_eq!(
            choose_present_mode(&metal, PresentMode::LowLatency),
            P::Fifo
        );
        assert_eq!(
            choose_present_mode(&metal, PresentMode::Immediate),
            P::Immediate
        );
        let vulkan = [P::Fifo, P::Mailbox];
        assert_eq!(
            choose_present_mode(&vulkan, PresentMode::LowLatency),
            P::Mailbox
        );
        assert_eq!(
            choose_present_mode(&vulkan, PresentMode::Immediate),
            P::Mailbox
        );
        assert_eq!(
            choose_present_mode(&[P::Fifo], PresentMode::Immediate),
            P::Fifo
        );
    }
}
