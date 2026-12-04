use std::fmt;

use log::{debug, info, warn};
use wgpu::wgt::WgpuHasDisplayHandle;
use wgpu::{
    CompositeAlphaMode, CurrentSurfaceTexture, DisplayAndWindowHandle, PresentMode, RenderPass,
    Surface, SurfaceColorSpace, SurfaceConfiguration, TextureFormat, TextureUsages,
    TextureViewDescriptor,
};

use crate::gpu::{Gpu, GpuError, choose_present_mode};
use crate::scene::Rgba;

#[derive(Debug)]
pub struct WindowSurface<W> {
    window: W,
    surface: Surface<'static>,
    config: SurfaceConfiguration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drawn {
    Presented,
    Skipped,
    /// The surface was reconfigured or recreated; draw again.
    Retry,
}

#[derive(Debug)]
pub enum DrawError {
    Validation,
    Recreate(wgpu::CreateSurfaceError),
}

impl fmt::Display for DrawError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Validation => f.write_str("the GPU rejected the window surface"),
            Self::Recreate(error) => {
                write!(f, "cannot create the window surface again: {error}")
            }
        }
    }
}

impl std::error::Error for DrawError {}

impl<W: DisplayAndWindowHandle + Clone + 'static> WindowSurface<W> {
    /// Opens the GPU for `window` and configures its surface at `size`
    /// physical pixels. `forced` overrides the default `Fifo` present mode
    /// when the surface offers it.
    ///
    /// # Errors
    ///
    /// No adapter can draw to the window, the device request fails, or the
    /// surface cannot be created.
    pub fn open(
        display: Box<dyn WgpuHasDisplayHandle>,
        window: W,
        size: (u32, u32),
        forced: Option<PresentMode>,
    ) -> Result<(Gpu, Self), GpuError> {
        let instance = Gpu::instance(Some(display));
        let surface = instance
            .create_surface(window.clone())
            .map_err(GpuError::Surface)?;
        let gpu = Gpu::open(instance, Some(&surface), false)?;
        let this = Self::configured(&gpu, window, surface, size, forced)?;
        Ok((gpu, this))
    }

    /// The surface of another window drawn with `gpu`, configured as
    /// `open` does.
    ///
    /// # Errors
    ///
    /// The surface cannot be created, or the GPU's adapter cannot draw to
    /// it.
    pub fn attach(
        gpu: &Gpu,
        window: W,
        size: (u32, u32),
        forced: Option<PresentMode>,
    ) -> Result<Self, GpuError> {
        let surface = gpu
            .instance
            .create_surface(window.clone())
            .map_err(GpuError::Surface)?;
        if !gpu.adapter().is_surface_supported(&surface) {
            return Err(GpuError::SurfaceUnsupported);
        }
        Self::configured(gpu, window, surface, size, forced)
    }

    fn configured(
        gpu: &Gpu,
        window: W,
        surface: Surface<'static>,
        size: (u32, u32),
        forced: Option<PresentMode>,
    ) -> Result<Self, GpuError> {
        let caps = surface.get_capabilities(gpu.adapter());
        let format = caps
            .formats
            .iter()
            .copied()
            .find(wgpu::TextureFormat::is_srgb)
            .or_else(|| caps.formats.first().copied())
            .ok_or(GpuError::SurfaceUnsupported)?;
        let choice = choose_present_mode(&caps.present_modes, forced);
        if let Some(mode) = choice.not_offered {
            warn!(
                "present mode {mode:?} is not offered by this window surface, using {:?}",
                choice.mode
            );
        }
        info!("present mode {:?}", choice.mode);
        let config = SurfaceConfiguration {
            usage: TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: SurfaceColorSpace::Auto,
            width: size.0.max(1),
            height: size.1.max(1),
            present_mode: choice.mode,
            desired_maximum_frame_latency: 1,
            alpha_mode: caps
                .alpha_modes
                .first()
                .copied()
                .unwrap_or(CompositeAlphaMode::Auto),
            view_formats: Vec::new(),
        };
        let this = Self {
            window,
            surface,
            config,
        };
        this.configure(gpu);
        Ok(this)
    }

    #[must_use]
    pub fn format(&self) -> TextureFormat {
        self.config.format
    }

    #[must_use]
    pub fn size(&self) -> (u32, u32) {
        (self.config.width, self.config.height)
    }

    #[must_use]
    pub fn present_mode(&self) -> PresentMode {
        self.config.present_mode
    }

    pub fn resize(&mut self, gpu: &Gpu, size: (u32, u32)) {
        let (width, height) = (size.0.max(1), size.1.max(1));
        if (width, height) != (self.config.width, self.config.height) {
            self.config.width = width;
            self.config.height = height;
            self.configure(gpu);
        }
    }

    /// Clears the next surface texture to `background`, runs `draw` in the same
    /// render pass, calls `before_present` and presents it.
    ///
    /// # Errors
    ///
    /// The surface failed validation or could not be recreated after
    /// being lost.
    pub fn draw(
        &mut self,
        gpu: &Gpu,
        background: Rgba,
        draw: impl FnOnce(&mut RenderPass<'_>),
        before_present: impl FnOnce(),
    ) -> Result<Drawn, DrawError> {
        let (texture, suboptimal) = match self.surface.get_current_texture() {
            CurrentSurfaceTexture::Success(texture) => (texture, false),
            CurrentSurfaceTexture::Suboptimal(texture) => (texture, true),
            CurrentSurfaceTexture::Timeout => {
                warn!("window surface timed out, frame skipped");
                return Ok(Drawn::Skipped);
            }
            CurrentSurfaceTexture::Occluded => {
                debug!("window surface occluded, frame skipped");
                return Ok(Drawn::Skipped);
            }
            CurrentSurfaceTexture::Outdated => {
                self.configure(gpu);
                return Ok(Drawn::Retry);
            }
            CurrentSurfaceTexture::Lost => {
                debug!("window surface lost, creating it again");
                self.surface = gpu
                    .instance
                    .create_surface(self.window.clone())
                    .map_err(DrawError::Recreate)?;
                self.configure(gpu);
                return Ok(Drawn::Retry);
            }
            CurrentSurfaceTexture::Validation => return Err(DrawError::Validation),
        };
        let view = texture
            .texture
            .create_view(&TextureViewDescriptor::default());
        gpu.draw(&view, self.config.format, background, draw);
        before_present();
        gpu.queue().present(texture);
        if suboptimal {
            self.configure(gpu);
        }
        Ok(Drawn::Presented)
    }

    fn configure(&self, gpu: &Gpu) {
        self.surface.configure(gpu.device(), &self.config);
        debug!(
            "surface configured {}x{}, {:?}, {:?}",
            self.config.width, self.config.height, self.config.format, self.config.present_mode
        );
    }
}
