//! Transparent Vulkan surface for the Wayland overlay. Drawing also works without a window.
#![allow(
    unsafe_code,
    reason = "wgpu surface from raw Wayland display and surface handles"
)]

use std::{ffi::c_void, ptr::NonNull};

use raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, WaylandDisplayHandle, WaylandWindowHandle,
};

use crate::DisplayList;

#[path = "renderer.rs"]
mod renderer;
use renderer::Renderer;

/// What happened to a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presented {
    /// Committed to the surface.
    Done,
    /// No texture this time (resize in flight); nothing was committed. Try again.
    Skipped,
    /// The surface is gone; drop this `Gpu` and create a new one on the same `wl_surface`.
    Lost,
}

#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    #[error("cannot create a GPU surface: {0}")]
    Surface(String),
    #[error("no Vulkan adapter can present to this surface: {0}")]
    Adapter(String),
    #[error("cannot open the GPU device: {0}")]
    Device(String),
}

pub struct Gpu {
    // Field order is drop order: the surface goes before the device that owns it.
    surface: wgpu::Surface<'static>,
    renderer: Renderer,
    config: wgpu::SurfaceConfiguration,
    scale: f32,
    adapter: String,
}

/// Opens a Vulkan adapter without a surface and returns its name: what `handos doctor` uses
/// to tell whether the chosen driver works, without a window.
pub fn probe_adapter() -> Result<String, RenderError> {
    let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
    desc.backends = wgpu::Backends::VULKAN;
    let instance = wgpu::Instance::new(desc);
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::LowPower,
        compatible_surface: None,
        force_fallback_adapter: false,
        apply_limit_buckets: false,
    }))
    .map_err(|e| RenderError::Adapter(e.to_string()))?;
    let info = adapter.get_info();
    Ok(format!("{} ({:?})", info.name, info.backend))
}

impl Gpu {
    /// # Safety
    ///
    /// `display` must be a live `wl_display*` and `surface` a live `wl_surface*` created on it,
    /// and both must outlive the returned `Gpu` (drop the `Gpu` first).
    pub unsafe fn new(
        display: NonNull<c_void>,
        surface: NonNull<c_void>,
    ) -> Result<Self, RenderError> {
        let mut desc = wgpu::InstanceDescriptor::new_without_display_handle();
        desc.backends = wgpu::Backends::VULKAN;
        let instance = wgpu::Instance::new(desc);
        // SAFETY: the caller guarantees both handles are live and outlive the surface.
        let wsurface = unsafe {
            instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: Some(RawDisplayHandle::Wayland(WaylandDisplayHandle::new(
                    display,
                ))),
                raw_window_handle: RawWindowHandle::Wayland(WaylandWindowHandle::new(surface)),
            })
        }
        .map_err(|e| RenderError::Surface(e.to_string()))?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: Some(&wsurface),
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }))
        .map_err(|e| RenderError::Adapter(e.to_string()))?;
        let info = adapter.get_info();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("handos-overlay"),
            required_limits:
                wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()),
            ..Default::default()
        }))
        .map_err(|e| RenderError::Device(e.to_string()))?;

        let caps = wsurface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| !f.is_srgb())
            .or_else(|| caps.formats.first().copied())
            .ok_or_else(|| RenderError::Surface("the surface offers no formats".into()))?;
        // The shader writes premultiplied colour. Wayland buffers are premultiplied too, so
        // `Inherit` is equivalent there. Anything else would blend wrongly or, if opaque, cover
        // the desktop: refuse rather than guess.
        let alpha_mode = [
            wgpu::CompositeAlphaMode::PreMultiplied,
            wgpu::CompositeAlphaMode::Inherit,
        ]
        .into_iter()
        .find(|m| caps.alpha_modes.contains(m))
        .ok_or_else(|| {
            RenderError::Surface(format!(
                "no premultiplied alpha mode (offered {:?}): the overlay could not be transparent",
                caps.alpha_modes
            ))
        })?;
        let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
            wgpu::PresentMode::Mailbox
        } else {
            wgpu::PresentMode::Fifo
        };
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            color_space: Default::default(),
            width: 1,
            height: 1,
            present_mode,
            desired_maximum_frame_latency: 1,
            alpha_mode,
            // Render through a plain UNORM view even when only sRGB surfaces are available.
            // That keeps both blending and the compositor's premultiplication in sRGB bytes.
            view_formats: if format.is_srgb() {
                vec![format.remove_srgb_suffix()]
            } else {
                vec![]
            },
        };

        let renderer = Renderer::new(device, queue, format);
        Ok(Self {
            surface: wsurface,
            renderer,
            config,
            scale: 1.0,
            adapter: format!("{} ({:?})", info.name, info.backend),
        })
    }

    pub fn adapter(&self) -> &str {
        &self.adapter
    }

    /// Sets the surface size in buffer pixels and the logical → pixel scale for primitives.
    pub fn resize(&mut self, width_px: u32, height_px: u32, scale: f32) {
        self.config.width = width_px.max(1);
        self.config.height = height_px.max(1);
        self.scale = scale.max(1.0);
        self.surface.configure(&self.renderer.device, &self.config);
    }

    /// Records, submits and presents one frame (an empty list clears the surface).
    pub fn render(&mut self, list: &DisplayList) -> Presented {
        let frame = match self.surface.get_current_texture() {
            wgpu::CurrentSurfaceTexture::Success(t)
            | wgpu::CurrentSurfaceTexture::Suboptimal(t) => t,
            wgpu::CurrentSurfaceTexture::Outdated => {
                self.surface.configure(&self.renderer.device, &self.config);
                return Presented::Skipped;
            }
            // A lost surface cannot be revived by reconfiguring it; the owner recreates `Gpu`.
            wgpu::CurrentSurfaceTexture::Lost => return Presented::Lost,
            _ => return Presented::Skipped,
        };
        self.renderer.render(&frame.texture, list, self.scale);
        self.renderer.queue.present(frame);
        Presented::Done
    }
}
