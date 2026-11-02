use std::fmt;

use log::info;
use wgpu::{
    Adapter, AdapterInfo, Color, CommandEncoderDescriptor, Device, DeviceDescriptor, Instance,
    InstanceDescriptor, InstanceFlags, LoadOp, Operations, PowerPreference, PresentMode, Queue,
    RenderPassColorAttachment, RenderPassDescriptor, RequestAdapterOptions, StoreOp, Surface,
    TextureView,
};

use wgpu::wgt::WgpuHasDisplayHandle;

use crate::block_on::block_on;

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
            label: Some("glyph"),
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
        Self::open(Self::instance(None), None, true)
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

    pub fn clear(&self, target: &TextureView, color: Color) {
        let mut encoder = self
            .device
            .create_command_encoder(&CommandEncoderDescriptor {
                label: Some("clear"),
            });
        drop(encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("clear"),
            color_attachments: &[Some(RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: LoadOp::Clear(color),
                    store: StoreOp::Store,
                },
            })],
            ..RenderPassDescriptor::default()
        }));
        self.queue.submit([encoder.finish()]);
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
