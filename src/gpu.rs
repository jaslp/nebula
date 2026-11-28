//! GPU-accelerated image processing via wgpu compute shaders.
//!
//! Heavy kernels (sigma-clipping stacking, sky refinement, light pollution
//! reduction, develop stretch) run on the GPU. The CPU only handles I/O and
//! the final display/export.

use anyhow::{Context, Result};
use wgpu::util::DeviceExt;

/// A loaded frame: RGBA8 pixels plus dimensions.
#[derive(Clone)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>, // RGBA8, row-major
}

impl Frame {
    pub fn new(width: u32, height: u32, pixels: Vec<u8>) -> Result<Self> {
        let expected = (width as usize) * (height as usize) * 4;
        anyhow::ensure!(
            pixels.len() == expected,
            "frame pixel buffer size mismatch: got {}, expected {}",
            pixels.len(),
            expected
        );
        Ok(Self { width, height, pixels })
    }

    /// Convert to f32 RGBA (0..1) for GPU upload.
    pub fn to_f32(&self) -> Vec<f32> {
        let mut out = Vec::with_capacity(self.pixels.len());
        for &b in &self.pixels {
            out.push(b as f32 / 255.0);
        }
        out
    }
}

/// GPU context holding the device, queue and compute pipelines.
pub struct GpuContext {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub adapter_info: String,
}

impl GpuContext {
    /// Initialize wgpu (blocking). Returns None if no adapter is available.
    pub fn new() -> Result<Option<Self>> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::all(),
            ..wgpu::InstanceDescriptor::new_without_display_handle() });
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: false, apply_limit_buckets: false, }))
        .context("no GPU adapter found")?;

        let info = adapter.get_info();
        let adapter_info = format!("{} ({:?})", info.name, info.backend);

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("nebula-device"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(), experimental_features: wgpu::ExperimentalFeatures::disabled(), memory_hints: wgpu::MemoryHints::default(),
            trace: wgpu::Trace::Off,
        }))
        .context("failed to request GPU device")?;

        Ok(Some(Self { device, queue, adapter_info }))
    }

    /// Sigma-clipping stacking across N frames.
    ///
    /// For each pixel, computes the mean/std across frames, then averages the
    /// frames whose value is within `sigma` standard deviations of the mean.
    /// Returns the stacked RGBA8 frame.
    pub fn stack_sigma_clip(&self, frames: &[Frame], sigma: f32) -> Result<Frame> {
        anyhow::ensure!(!frames.is_empty(), "no frames to stack");
        let width = frames[0].width;
        let height = frames[0].height;
        for f in frames {
            anyhow::ensure!(
                f.width == width && f.height == height,
                "frame dimensions mismatch"
            );
        }

        let n = frames.len() as u32;
        let pixel_count = (width * height) as usize;

        // Upload all frames as f32 RGBA.
        let mut data = Vec::with_capacity(n as usize * pixel_count * 4);
        for f in frames {
            data.extend(f.to_f32());
        }

        let frames_buf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("frames-buf"),
            contents: bytemuck::cast_slice(&data),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });

        let output_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("output-buf"),
            size: (pixel_count * 4 * 4) as u64, // RGBA f32
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });

        let output_staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("output-staging"),
            size: (pixel_count * 4 * 4) as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Params uniform: width, height, num_frames, sigma
        let params = Params {
            width,
            height,
            num_frames: n,
            sigma,
        };
        let params_buf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("params-buf"),
            contents: bytemuck::cast_slice(&[params]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let shader = self.device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("stack-shader"),
            source: wgpu::ShaderSource::Wgsl(
                include_str!("shaders/stack.wgsl").into(),
            ),
        });

        let bind_layout = self.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("stack-bind-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let pipeline_layout = self.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("stack-layout"),
            bind_group_layouts: &[Some(&bind_layout)],
            ..Default::default()
        });

        let pipeline = self.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("stack-pipeline"),
            layout: Some(&pipeline_layout),
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });

        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("stack-bind-group"),
            layout: &bind_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: frames_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: output_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: params_buf.as_entire_binding(),
                },
            ],
        });

        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("stack-encoder"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("stack-pass"),
                timestamp_writes: None, });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            let workgroups_x = (width + 15) / 16;
            let workgroups_y = (height + 15) / 16;
            pass.dispatch_workgroups(workgroups_x, workgroups_y, 1);
        }
        encoder.copy_buffer_to_buffer(
            &output_buf,
            0,
            &output_staging,
            0,
            (pixel_count * 4 * 4) as u64,
        );
        self.queue.submit(Some(encoder.finish()));

        // Read back
        let slice = output_staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None })?;
        rx.recv().context("map_async channel closed")?;

        let data = slice.get_mapped_range().context("failed to map output buffer")?;
        let mut out = vec![0u8; pixel_count * 4];
        for i in 0..pixel_count * 4 {
            let f = bytemuck::cast_slice::<u8, f32>(&data)[i];
            out[i] = (f.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
        drop(data);
        output_staging.unmap();

        Frame::new(width, height, out)
    }

    /// Develop stretch: apply a levels/stretch curve to a single frame.
    /// `black`/`white` are 0..1 levels; `gamma` is the gamma correction.
    pub fn develop(&self, frame: &Frame, black: f32, white: f32, gamma: f32) -> Result<Frame> {
        let width = frame.width;
        let height = frame.height;
        let pixel_count = (width * height) as usize;

        let data = frame.to_f32();
        let frames_buf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("develop-in"),
            contents: bytemuck::cast_slice(&data),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        });

        let output_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("develop-out"),
            size: (pixel_count * 4 * 4) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let output_staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("develop-staging"),
            size: (pixel_count * 4 * 4) as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let params = DevelopParams { width, height, black, white, gamma };
        let params_buf = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("develop-params"),
            contents: bytemuck::cast_slice(&[params]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let shader = self.device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("develop-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/develop.wgsl").into()),
        });

        let bind_layout = self.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("develop-bind-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let pipeline_layout = self.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("develop-layout"),
            bind_group_layouts: &[Some(&bind_layout)], ..Default::default() });

        let pipeline = self.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("develop-pipeline"),
            layout: Some(&pipeline_layout),
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });

        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("develop-bind-group"),
            layout: &bind_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: frames_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: output_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: params_buf.as_entire_binding() },
            ],
        });

        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("develop-encoder"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("develop-pass"),
                timestamp_writes: None, });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups((width + 15) / 16, (height + 15) / 16, 1);
        }
        encoder.copy_buffer_to_buffer(&output_buf, 0, &output_staging, 0, (pixel_count * 4 * 4) as u64);
        self.queue.submit(Some(encoder.finish()));

        let slice = output_staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.device.poll(wgpu::PollType::Wait { submission_index: None, timeout: None })?;
        rx.recv().context("map_async channel closed")?;

        let data = slice.get_mapped_range().context("failed to map output buffer")?;
        let mut out = vec![0u8; pixel_count * 4];
        for i in 0..pixel_count * 4 {
            let f = bytemuck::cast_slice::<u8, f32>(&data)[i];
            out[i] = (f.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
        drop(data);
        output_staging.unmap();

        Frame::new(width, height, out)
    }
}

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    width: u32,
    height: u32,
    num_frames: u32,
    sigma: f32,
}

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct DevelopParams {
    width: u32,
    height: u32,
    black: f32,
    white: f32,
    gamma: f32,
}













