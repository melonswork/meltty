//! The shared GPU context.

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::atlas::{AtlasGlyph, AtlasOptions, AtlasReset, AtlasStats, GlyphAtlas, GlyphBitmap};
use crate::frame::{EncodeContext, FrameResources, TargetView, encode_frame};
use crate::images::{
    DEFAULT_IMAGE_BUDGET, DEFAULT_MAX_IMAGE_SIZE, ImageCache, ImageData, ImageInfo,
};
use crate::offscreen::OffscreenTarget;
use crate::pipelines::{Globals, Pipelines, SharedLayouts};
use crate::{RenderError, Scene, TextRendering};

/// Which GPU to prefer on machines with more than one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GpuPreference {
    /// The integrated GPU: a terminal does not need more, and waking a
    /// discrete GPU costs battery.
    #[default]
    LowPower,
    /// The discrete GPU.
    HighPerformance,
}

type DisplayHook = Box<dyn Fn(wgpu::InstanceDescriptor) -> wgpu::InstanceDescriptor + Send + Sync>;

/// Options for creating a [`Renderer`].
pub struct RendererOptions {
    /// Which GPU to prefer.
    pub gpu: GpuPreference,
    /// Graphics APIs to try. `None`: the platform's primary API (Metal on
    /// macOS, Vulkan on Linux) with a fallback to OpenGL ES if it cannot
    /// draw to the window or finds no adapter. The `WGPU_BACKEND`
    /// environment variable overrides both.
    pub backends: Option<wgpu::Backends>,
    /// Glyph atlas size limits.
    pub atlas: AtlasOptions,
    /// GPU memory for image textures, in bytes; least recently used images
    /// are evicted beyond it. Default 256 MiB. Changeable later with
    /// [`Renderer::set_image_budget`].
    pub image_budget: u64,
    /// Largest image texture side; bigger images are downscaled on upload.
    /// Default 8192, also limited by the GPU.
    pub max_image_size: u32,
    display: Option<DisplayHook>,
}

impl Default for RendererOptions {
    fn default() -> RendererOptions {
        RendererOptions {
            gpu: GpuPreference::default(),
            backends: None,
            atlas: AtlasOptions::default(),
            image_budget: DEFAULT_IMAGE_BUDGET,
            max_image_size: DEFAULT_MAX_IMAGE_SIZE,
            display: None,
        }
    }
}

impl RendererOptions {
    /// Connects the renderer to the platform display (with winit: the
    /// event loop's `OwnedDisplayHandle`). Required for the OpenGL backend
    /// to present on Wayland; unused by Metal and Vulkan.
    #[must_use]
    pub fn with_display_handle<D>(mut self, display: D) -> RendererOptions
    where
        D: wgpu::rwh::HasDisplayHandle + fmt::Debug + Clone + Send + Sync + 'static,
    {
        self.display = Some(Box::new(move |desc: wgpu::InstanceDescriptor| {
            desc.with_display_handle(Box::new(display.clone()))
        }));
        self
    }
}

impl fmt::Debug for RendererOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RendererOptions")
            .field("gpu", &self.gpu)
            .field("backends", &self.backends)
            .field("atlas", &self.atlas)
            .field("image_budget", &self.image_budget)
            .field("max_image_size", &self.max_image_size)
            .field("display", &self.display.is_some())
            .finish()
    }
}

/// What happened to a frame.
#[must_use]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FrameStatus {
    /// The frame was drawn.
    Drawn,
    /// The frame was drawn without its glyphs: the scene holds glyphs from
    /// before a glyph atlas reset. Build the scene again and draw it.
    StaleGlyphs,
    /// Nothing was drawn: the window has no area or is occluded. Draw
    /// again on the next redraw request (the window system sends one
    /// when that changes).
    Skipped,
    /// Nothing was drawn: the GPU did not provide a frame in time (the
    /// window may be hidden) or the surface kept changing while one was
    /// acquired. Nothing may ask for another frame: draw again a little
    /// later.
    Retry,
}

/// Error and device-loss reports from wgpu callbacks.
#[derive(Debug, Default)]
struct DeviceHealth {
    errors: AtomicU64,
    last_error: Mutex<Option<String>>,
    lost: AtomicBool,
}

/// The GPU context shared by all render targets: adapter, device, queue,
/// shaders and pipelines.
///
/// Create one per process and draw every window through it. All methods
/// take `&mut self` or `&self` on one thread (the event loop's); wgpu
/// itself is thread-safe, but the renderer's caches are not shared.
pub struct Renderer {
    pub(crate) instance: wgpu::Instance,
    pub(crate) adapter: wgpu::Adapter,
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    pub(crate) layouts: SharedLayouts,
    /// Pipelines per target format, created when a target of a new format
    /// is created.
    pipelines: Vec<(wgpu::TextureFormat, Pipelines)>,
    atlas: GlyphAtlas,
    images: ImageCache,
    text: TextRendering,
    health: Arc<DeviceHealth>,
}

// The renderer may be moved to (or shared with) another thread.
const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Renderer>();
};

impl fmt::Debug for Renderer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Renderer")
            .field("adapter", &self.adapter.get_info().name)
            .field("backend", &self.adapter.get_info().backend)
            .finish_non_exhaustive()
    }
}

impl Renderer {
    /// A renderer without a window, for offscreen rendering (tests,
    /// `meltty --snapshot`).
    ///
    /// Returns [`RenderError::NoAdapter`] on machines without any GPU
    /// adapter, which headless tests treat as "skip".
    pub fn new_headless(options: RendererOptions) -> Result<Renderer, RenderError> {
        Renderer::create(&options, |_| Ok(None)).map(|(renderer, _)| renderer)
    }

    /// Creates the instance, lets `make_surface` create a surface from it
    /// (so the adapter can be chosen to present to it), then the adapter
    /// and device. Retries with OpenGL if the primary API cannot make the
    /// surface (no Vulkan driver: its instance has no backend at all) or
    /// has no adapter.
    pub(crate) fn create(
        options: &RendererOptions,
        mut make_surface: impl FnMut(
            &wgpu::Instance,
        ) -> Result<Option<wgpu::Surface<'static>>, RenderError>,
    ) -> Result<(Renderer, Option<wgpu::Surface<'static>>), RenderError> {
        let attempts = match wgpu::Backends::from_env().or(options.backends) {
            Some(backends) => vec![backends],
            None => vec![wgpu::Backends::PRIMARY, wgpu::Backends::GL],
        };
        let mut failures = Vec::new();
        for backends in attempts {
            let backends = backends & wgpu::Instance::enabled_backend_features();
            if backends.is_empty() {
                continue;
            }
            let mut desc = wgpu::InstanceDescriptor {
                backends,
                flags: wgpu::InstanceFlags::default().with_env(),
                memory_budget_thresholds: Default::default(),
                backend_options: wgpu::BackendOptions::default().with_env(),
                display: None,
            };
            if let Some(hook) = &options.display {
                desc = hook(desc);
            }
            let instance = wgpu::Instance::new(desc);
            let surface = match make_surface(&instance) {
                Ok(surface) => surface,
                Err(e) => {
                    log::info!("no window surface for {backends:?}: {e}");
                    failures.push(format!("{backends:?}: {e}"));
                    continue;
                }
            };
            let adapter =
                pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: match options.gpu {
                        GpuPreference::LowPower => wgpu::PowerPreference::LowPower,
                        GpuPreference::HighPerformance => wgpu::PowerPreference::HighPerformance,
                    },
                    force_fallback_adapter: false,
                    compatible_surface: surface.as_ref(),
                    apply_limit_buckets: false,
                }));
            match adapter {
                Ok(adapter) => {
                    let renderer = Renderer::with_adapter(instance, adapter, options)?;
                    return Ok((renderer, surface));
                }
                Err(e) => {
                    log::info!("no GPU adapter for {backends:?}: {e}");
                    failures.push(format!("{backends:?}: {e}"));
                }
            }
        }
        if failures.is_empty() {
            failures.push("no graphics API enabled".to_owned());
        }
        Err(RenderError::NoAdapter(failures.join("; ")))
    }

    fn with_adapter(
        instance: wgpu::Instance,
        adapter: wgpu::Adapter,
        options: &RendererOptions,
    ) -> Result<Renderer, RenderError> {
        let info = adapter.get_info();
        log::info!(
            "GPU adapter: {} ({:?}, {:?})",
            info.name,
            info.backend,
            info.device_type
        );
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
                label: Some("meltty"),
                required_features: wgpu::Features::empty(),
                // Everything the adapter offers, so large atlases and images
                // work where the hardware allows them.
                required_limits: adapter.limits(),
                memory_hints: wgpu::MemoryHints::MemoryUsage,
                ..Default::default()
            }))?;

        let health = Arc::new(DeviceHealth::default());
        {
            let health = health.clone();
            device.on_uncaptured_error(Arc::new(move |error: wgpu::Error| {
                health.errors.fetch_add(1, Ordering::Relaxed);
                log::error!("wgpu error: {error}");
                if let Ok(mut last) = health.last_error.lock() {
                    *last = Some(error.to_string());
                }
            }));
        }
        {
            let health = health.clone();
            device.set_device_lost_callback(move |reason, message| {
                health.lost.store(true, Ordering::Relaxed);
                log::error!("GPU device lost ({reason:?}): {message}");
            });
        }

        let layouts = SharedLayouts::new(&device);
        let atlas = GlyphAtlas::new(
            &device,
            &layouts.atlas,
            &layouts.linear_sampler,
            &options.atlas,
        );
        let images = ImageCache::new(
            &device,
            &layouts.image,
            &layouts.linear_sampler,
            options.image_budget,
            options.max_image_size,
        );
        Ok(Renderer {
            instance,
            adapter,
            device,
            queue,
            layouts,
            pipelines: Vec::new(),
            atlas,
            images,
            text: TextRendering::default(),
            health,
        })
    }

    /// Takes over the settings of `old`, the renderer this one replaces
    /// after a device loss, and starts the glyph atlas after its
    /// generations so glyph handles from `old` are invalid here.
    pub(crate) fn carry_over(&mut self, old: &Renderer) {
        self.text = old.text;
        self.images.set_budget(old.images.budget());
        self.atlas.follow(&old.atlas);
    }

    /// The wgpu device, for callers that need to create their own GPU
    /// resources.
    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    /// The wgpu queue.
    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// Name, backend and type of the GPU in use.
    pub fn adapter_info(&self) -> wgpu::AdapterInfo {
        self.adapter.get_info()
    }

    /// Largest texture side the device supports, in pixels. Bounds render
    /// targets, glyph atlases and images.
    pub fn max_texture_size(&self) -> u32 {
        self.device.limits().max_texture_dimension_2d
    }

    /// Number of wgpu errors reported so far (logged as they happen). A
    /// correct renderer keeps this at zero; tests assert it.
    pub fn error_count(&self) -> u64 {
        self.health.errors.load(Ordering::Relaxed)
    }

    /// The message of the most recent wgpu error, if any.
    pub fn last_error(&self) -> Option<String> {
        self.health.last_error.lock().ok().and_then(|e| e.clone())
    }

    /// Whether the device was lost. [`Renderer::recover`] moves the
    /// renderer and its window surfaces to a new device; offscreen targets
    /// must be created again.
    pub fn is_device_lost(&self) -> bool {
        self.health.lost.load(Ordering::Relaxed)
    }

    /// The glyph cached under `key`, rasterized with `rasterize` and
    /// uploaded to the glyph atlas the first time the key is seen.
    ///
    /// Keys are the caller's: anything that identifies a bitmap (font face,
    /// glyph id, size, subpixel offset, style). The closure is called at most
    /// once per key; `None` from it, an empty bitmap, or one that cannot be
    /// stored (bigger than the atlas limit, too little data) is remembered
    /// as "nothing to draw" and returned as `Ok(None)`.
    ///
    /// When the atlas is full at its size limit it is reset and this returns
    /// [`AtlasReset`]: discard the scene being built and build it again.
    /// The lookup costs one hash map probe; nothing is allocated unless the
    /// glyph is new.
    pub fn glyph<'a>(
        &mut self,
        key: u64,
        rasterize: impl FnOnce() -> Option<GlyphBitmap<'a>>,
    ) -> Result<Option<AtlasGlyph>, AtlasReset> {
        self.atlas
            .get_or_insert(&self.device, &self.queue, key, rasterize)
    }

    /// Forgets every cached glyph, for example after a font or font size
    /// change. All [`AtlasGlyph`]s become invalid; the textures are kept.
    pub fn clear_glyphs(&mut self) {
        self.atlas.clear();
    }

    /// Sizes and occupancy of the glyph atlas.
    pub fn atlas_stats(&self) -> AtlasStats {
        self.atlas.stats()
    }

    /// Makes sure the image `key` is on the GPU, uploading it from `load`
    /// the first time (and again after it was evicted), and returns its
    /// size.
    ///
    /// Call it for every image of a frame while building the scene: it also
    /// marks the image as used, so images of the frame being built are
    /// never evicted to make room for others. `None` if `load` returns
    /// `None` or invalid data (logged).
    pub fn image<'a>(
        &mut self,
        key: u64,
        load: impl FnOnce() -> Option<ImageData<'a>>,
    ) -> Option<ImageInfo> {
        self.images.ensure(&self.device, &self.queue, key, load)
    }

    /// Replaces the pixels of image `key` with `data` (an animation shows
    /// its next frame, the image was edited), and marks it as used like
    /// [`image`](Renderer::image). An image of the same size keeps its
    /// texture, which is written over; otherwise (or if it is not on the
    /// GPU) it is uploaded as new. `None` for invalid data (logged; the
    /// old image is dropped).
    pub fn update_image(&mut self, key: u64, data: &ImageData<'_>) -> Option<ImageInfo> {
        self.images.update(&self.device, &self.queue, key, data)
    }

    /// Whether the image `key` is on the GPU.
    pub fn has_image(&self, key: u64) -> bool {
        self.images.get(key).is_some()
    }

    /// Drops the image `key` from the GPU (the terminal deleted it).
    /// Returns whether it was there.
    pub fn remove_image(&mut self, key: u64) -> bool {
        self.images.remove(key)
    }

    /// Drops every image from the GPU.
    pub fn clear_images(&mut self) {
        self.images.clear();
    }

    /// Changes the image memory budget, evicting images not used in the
    /// frame being built if the cache is now over it.
    pub fn set_image_budget(&mut self, bytes: u64) {
        self.images.set_budget(bytes);
    }

    /// GPU memory taken by image textures, in bytes.
    pub fn image_memory(&self) -> u64 {
        self.images.used_bytes()
    }

    /// Number of images on the GPU.
    pub fn image_count(&self) -> usize {
        self.images.len()
    }

    /// Sets how glyph coverage is adjusted for weight (applies to the next
    /// frame of every target). Out-of-range values are clamped.
    pub fn set_text_rendering(&mut self, text: TextRendering) {
        self.text = text.sanitized();
    }

    /// The current text weight adjustments.
    pub fn text_rendering(&self) -> TextRendering {
        self.text
    }

    /// Creates the pipelines for `format` unless they exist. Returns their
    /// index in `self.pipelines`.
    pub(crate) fn prepare_format(&mut self, format: wgpu::TextureFormat) -> usize {
        match self.pipelines.iter().position(|(f, _)| *f == format) {
            Some(index) => index,
            None => {
                let pipelines = self.layouts.create_pipelines(&self.device, format);
                self.pipelines.push((format, pipelines));
                self.pipelines.len() - 1
            }
        }
    }

    pub(crate) fn new_frame_resources(&self) -> FrameResources {
        FrameResources::new(&self.device, &self.layouts)
    }

    /// Encodes `scene` into `target` and submits it.
    pub(crate) fn draw(
        &mut self,
        frame: &mut FrameResources,
        target: &TargetView<'_>,
        format: wgpu::TextureFormat,
        scene: &Scene,
    ) -> Result<FrameStatus, RenderError> {
        if self.is_device_lost() {
            return Err(RenderError::DeviceLost);
        }
        let index = self.prepare_format(format);
        let pipelines = &self.pipelines[index].1;
        let glyphs_valid = scene.glyphs_valid_for(self.atlas.generation());
        let cx = EncodeContext {
            device: &self.device,
            queue: &self.queue,
            pipelines,
            globals: Globals {
                viewport: [0.0; 2],
                text_gamma: self.text.gamma,
                text_contrast: self.text.contrast,
            },
            atlas: self.atlas.bind_group(),
            glyphs_valid,
            images: &self.images,
        };
        let commands = encode_frame(&cx, frame, target, scene);
        self.queue.submit([commands]);
        self.atlas.end_frame();
        self.images.end_frame();
        if glyphs_valid {
            Ok(FrameStatus::Drawn)
        } else {
            log::debug!("scene holds glyphs from before an atlas reset, drawn without them");
            Ok(FrameStatus::StaleGlyphs)
        }
    }

    /// Draws `scene` into an offscreen target. Read the result with
    /// [`Renderer::read_pixels`].
    pub fn render_offscreen(
        &mut self,
        target: &mut OffscreenTarget,
        scene: &Scene,
    ) -> Result<FrameStatus, RenderError> {
        let (view, frame, width, height) = target.parts();
        let target = TargetView {
            view,
            width,
            height,
            keeps_alpha: true,
        };
        self.draw(frame, &target, OffscreenTarget::FORMAT, scene)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The graphics APIs `create` tries with default options, as it
    /// decides them.
    fn enabled_attempts() -> usize {
        match wgpu::Backends::from_env() {
            Some(backends) => {
                usize::from(!(backends & wgpu::Instance::enabled_backend_features()).is_empty())
            }
            None => [wgpu::Backends::PRIMARY, wgpu::Backends::GL]
                .into_iter()
                .filter(|b| !(*b & wgpu::Instance::enabled_backend_features()).is_empty())
                .count(),
        }
    }

    #[test]
    fn a_graphics_api_without_a_window_surface_falls_through_to_the_next() {
        // Without a Vulkan driver the Vulkan instance cannot make the
        // window's surface: OpenGL must still be tried after it.
        let mut tried = 0;
        let result = Renderer::create(&RendererOptions::default(), |_| {
            tried += 1;
            Err(RenderError::SurfaceUnsupported)
        });
        match result {
            Err(RenderError::NoAdapter(reason)) => {
                assert_eq!(tried, enabled_attempts(), "{reason}");
                assert_eq!(
                    reason.matches("cannot present").count(),
                    tried,
                    "every attempt's failure is reported: {reason}"
                );
            }
            Err(e) => panic!("the first surface failure ended the search: {e}"),
            Ok(_) => panic!("a renderer without a surface"),
        }
    }
}
