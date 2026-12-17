//! Error types.

/// Errors from creating GPU resources or rendering.
#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    /// No GPU adapter (not even a software one) is available, or none that
    /// can draw to the window: the reasons, per graphics API. Headless
    /// tests treat this as "skip".
    #[error("no suitable GPU adapter ({0})")]
    NoAdapter(String),
    /// The adapter refused to create a device.
    #[error("failed to create the GPU device: {0}")]
    RequestDevice(#[from] wgpu::RequestDeviceError),
    /// wgpu could not create a surface for the window.
    #[error("failed to create a window surface: {0}")]
    CreateSurface(#[from] wgpu::CreateSurfaceError),
    /// The GPU adapter cannot present to the window's surface.
    #[error("the GPU cannot present to this window")]
    SurfaceUnsupported,
    /// Acquiring a frame from the window's surface failed.
    #[error("window surface error: {0}")]
    Surface(String),
    /// A render target was requested with a size the GPU cannot handle.
    #[error("invalid render target size {width}x{height} (each side must be 1..={max})")]
    InvalidSize {
        /// Requested width.
        width: u32,
        /// Requested height.
        height: u32,
        /// Largest supported side.
        max: u32,
    },
    /// Reading a frame back from the GPU failed.
    #[error("reading the frame back from the GPU failed: {0}")]
    Readback(String),
    /// The GPU device was lost (driver reset, GPU removed). All renderer
    /// resources must be recreated.
    #[error("the GPU device was lost")]
    DeviceLost,
}
