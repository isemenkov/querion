use std::fmt;
use std::sync::mpsc;

use log::info;
use wgpu::{
    Adapter, AdapterInfo, BufferDescriptor, BufferUsages, COPY_BYTES_PER_ROW_ALIGNMENT,
    CommandEncoderDescriptor, Device, DeviceDescriptor, Extent3d, Instance, InstanceDescriptor,
    InstanceFlags, LoadOp, MapMode, Operations, Origin3d, PollType, PowerPreference, PresentMode,
    Queue, RenderPass, RenderPassColorAttachment, RenderPassDescriptor, RequestAdapterOptions,
    StoreOp, Surface, TexelCopyBufferInfo, TexelCopyBufferLayout, TexelCopyTextureInfo, Texture,
    TextureAspect, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages, TextureView,
    TextureViewDescriptor,
};

use wgpu::wgt::WgpuHasDisplayHandle;

use crate::block_on::block_on;
use crate::scene::Rgba;

#[derive(Debug)]
pub struct Gpu {
    pub(crate) instance: Instance,
    adapter: Adapter,
    device: Device,
    queue: Queue,
}

#[derive(Debug)]
pub enum GpuError {
    NoAdapter,
    Device(wgpu::RequestDeviceError),
    Surface(wgpu::CreateSurfaceError),
    SurfaceUnsupported,
}

impl fmt::Display for GpuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoAdapter => f.write_str("no GPU adapter can draw to this window"),
            Self::Device(error) => write!(f, "cannot open the GPU device: {error}"),
            Self::Surface(error) => write!(f, "cannot create the window surface: {error}"),
            Self::SurfaceUnsupported => f.write_str("the GPU adapter cannot draw to this window"),
        }
    }
}

impl std::error::Error for GpuError {}

impl Gpu {
    pub(crate) fn instance(display: Option<Box<dyn WgpuHasDisplayHandle>>) -> Instance {
        let mut descriptor = match display {
            Some(display) => InstanceDescriptor::new_with_display_handle(display),
            None => InstanceDescriptor::new_without_display_handle(),
        };
        descriptor.backends = wgpu::Backends::VULKAN;
        descriptor.flags = InstanceFlags::from_build_config().with_env();
        Instance::new(descriptor)
    }

    pub(crate) fn open(
        instance: Instance,
        surface: Option<&Surface<'_>>,
        force_fallback_adapter: bool,
    ) -> Result<Self, GpuError> {
        let adapter = block_on(instance.request_adapter(&RequestAdapterOptions {
            power_preference: PowerPreference::default(),
            force_fallback_adapter,
            compatible_surface: surface,
            apply_limit_buckets: false,
        }))
        .map_err(|_| GpuError::NoAdapter)?;
        let info = adapter.get_info();
        info!(
            "GPU adapter {} ({:?}), driver {} {}, backend {}",
            info.name, info.device_type, info.driver, info.driver_info, info.backend
        );
        let (device, queue) = block_on(adapter.request_device(&DeviceDescriptor {
            label: Some("querion"),
            ..DeviceDescriptor::default()
        }))
        .map_err(GpuError::Device)?;
        Ok(Self {
            instance,
            adapter,
            device,
            queue,
        })
    }

    /// Opens the fallback (software) adapter with no window, for tests
    /// and offscreen drawing.
    ///
    /// # Errors
    ///
    /// No fallback adapter, or the device request fails.
    pub fn offscreen() -> Result<Self, GpuError> {
        Self::headless(true)
    }

    /// Opens an adapter with no window: the fallback (software) one when
    /// `software`, otherwise the default one.
    ///
    /// # Errors
    ///
    /// No such adapter, or the device request fails.
    pub fn headless(software: bool) -> Result<Self, GpuError> {
        Self::open(Self::instance(None), None, software)
    }

    #[must_use]
    pub fn adapter(&self) -> &Adapter {
        &self.adapter
    }

    #[must_use]
    pub fn adapter_info(&self) -> AdapterInfo {
        self.adapter.get_info()
    }

    #[must_use]
    pub fn device(&self) -> &Device {
        &self.device
    }

    #[must_use]
    pub fn queue(&self) -> &Queue {
        &self.queue
    }

    /// Clears `target`, a `format` texture, to `background`.
    pub fn clear(&self, target: &TextureView, format: TextureFormat, background: Rgba) {
        self.draw(target, format, background, |_| {});
    }

    /// Clears `target`, a `format` texture, to `background` and runs
    /// `draw` in the same render pass.
    pub fn draw(
        &self,
        target: &TextureView,
        format: TextureFormat,
        background: Rgba,
        draw: impl FnOnce(&mut RenderPass<'_>),
    ) {
        let mut encoder = self
            .device
            .create_command_encoder(&CommandEncoderDescriptor {
                label: Some("frame"),
            });
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("frame"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Clear(background.clear_color(format.is_srgb())),
                    store: StoreOp::Store,
                },
            })],
            ..RenderPassDescriptor::default()
        });
        draw(&mut pass);
        drop(pass);
        self.queue.submit([encoder.finish()]);
    }
}

/// A texture to draw into without a window, readable back to the CPU.
#[derive(Debug)]
pub struct OffscreenTarget {
    texture: Texture,
    view: TextureView,
    size: (u32, u32),
}

impl OffscreenTarget {
    /// A 4-byte-per-pixel `format` texture of `size` pixels.
    #[must_use]
    pub fn new(gpu: &Gpu, size: (u32, u32), format: TextureFormat) -> Self {
        let texture = gpu.device.create_texture(&TextureDescriptor {
            label: Some("offscreen"),
            size: Extent3d {
                width: size.0.max(1),
                height: size.1.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format,
            usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&TextureViewDescriptor::default());
        Self {
            texture,
            view,
            size,
        }
    }

    #[must_use]
    pub fn view(&self) -> &TextureView {
        &self.view
    }

    #[must_use]
    pub fn texture(&self) -> &Texture {
        &self.texture
    }

    #[must_use]
    pub fn format(&self) -> TextureFormat {
        self.texture.format()
    }

    #[must_use]
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    /// The pixels, row by row with no padding, or `None` if reading
    /// back fails.
    #[must_use]
    pub fn read(&self, gpu: &Gpu) -> Option<Vec<u8>> {
        let (width, height) = (self.size.0.max(1), self.size.1.max(1));
        let row = width * 4;
        let padded = row.div_ceil(COPY_BYTES_PER_ROW_ALIGNMENT) * COPY_BYTES_PER_ROW_ALIGNMENT;
        let buffer = gpu.device.create_buffer(&BufferDescriptor {
            label: Some("read back"),
            size: u64::from(padded) * u64::from(height),
            usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = gpu
            .device
            .create_command_encoder(&CommandEncoderDescriptor { label: None });
        encoder.copy_texture_to_buffer(
            TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: Origin3d::ZERO,
                aspect: TextureAspect::All,
            },
            TexelCopyBufferInfo {
                buffer: &buffer,
                layout: TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(height),
                },
            },
            Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
        );
        gpu.queue.submit([encoder.finish()]);
        let (sender, receiver) = mpsc::channel();
        buffer.slice(..).map_async(MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
        gpu.device.poll(PollType::wait_indefinitely()).ok()?;
        receiver.recv().ok()?.ok()?;
        let mapped = buffer.slice(..).get_mapped_range().ok()?;
        Some(
            mapped
                .chunks(padded as usize)
                .flat_map(|line| &line[..row as usize])
                .copied()
                .collect(),
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PresentChoice {
    pub mode: PresentMode,
    /// The forced mode, when the surface does not offer it.
    pub not_offered: Option<PresentMode>,
}

/// `Fifo` unless `forced` names an offered mode.
#[must_use]
pub fn choose_present_mode(offered: &[PresentMode], forced: Option<PresentMode>) -> PresentChoice {
    match forced {
        Some(mode) if offered.contains(&mode) => PresentChoice {
            mode,
            not_offered: None,
        },
        Some(mode) => PresentChoice {
            mode: PresentMode::Fifo,
            not_offered: Some(mode),
        },
        None => PresentChoice {
            mode: PresentMode::Fifo,
            not_offered: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use PresentMode::{Fifo, Immediate, Mailbox};

    #[test]
    fn fifo_when_both_offered() {
        assert_eq!(
            choose_present_mode(&[Mailbox, Fifo], None),
            PresentChoice {
                mode: Fifo,
                not_offered: None
            }
        );
    }

    #[test]
    fn fifo_when_only_fifo_offered() {
        assert_eq!(choose_present_mode(&[Fifo], None).mode, Fifo);
    }

    #[test]
    fn forced_mailbox_when_offered() {
        assert_eq!(
            choose_present_mode(&[Fifo, Immediate, Mailbox], Some(Mailbox)),
            PresentChoice {
                mode: Mailbox,
                not_offered: None
            }
        );
    }

    #[test]
    fn forced_fifo_when_offered() {
        assert_eq!(choose_present_mode(&[Mailbox, Fifo], Some(Fifo)).mode, Fifo);
    }

    #[test]
    fn forced_mailbox_not_offered_falls_back_to_fifo() {
        assert_eq!(
            choose_present_mode(&[Fifo], Some(Mailbox)),
            PresentChoice {
                mode: Fifo,
                not_offered: Some(Mailbox)
            }
        );
    }
}
