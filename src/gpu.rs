//! GPU-accelerated image processing via wgpu compute shaders.
//!
//! Heavy kernels (sigma-clipping stacking, sky refinement, light pollution
//! reduction, develop stretch) run on the GPU. The CPU only handles I/O and
//! the final display/export.

use anyhow::{Context, Result};
use wgpu::util::DeviceExt;

/// A loaded frame: floating-point RGBA pixels plus dimensions.
#[derive(Clone)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<f32>,             // RGBA32F, row-major
    pub valid_mask: Option<Vec<u32>>, // one validity bit per pixel, packed into u32 words
}

impl Frame {
    pub fn new(width: u32, height: u32, pixels: Vec<f32>) -> Result<Self> {
        anyhow::ensure!(width > 0 && height > 0, "frame dimensions must be non-zero");
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|pixels| pixels.checked_mul(4))
            .context("frame dimensions overflow")?;
        anyhow::ensure!(
            pixels.len() == expected,
            "frame pixel buffer size mismatch: got {}, expected {}",
            pixels.len(),
            expected
        );
        Ok(Self {
            width,
            height,
            pixels,
            valid_mask: None,
        })
    }

    fn with_valid_mask(mut self, valid_mask: Option<Vec<u32>>) -> Self {
        self.valid_mask = valid_mask;
        self
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct StackTimings {
    pub alignment_ms: f32,
    pub cpu_pack_queue_ms: f32,
    pub gpu_wait_readback_ms: f32,
}

const STACK_READBACK_RING_SIZE: usize = 2;

struct StackGpuSlot {
    frames: wgpu::Buffer,
    masks: wgpu::Buffer,
    output: wgpu::Buffer,
    staging: wgpu::Buffer,
    params: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

struct PendingTile {
    start_pixel: usize,
    end_pixel: usize,
    output_bytes: u64,
    receiver: std::sync::mpsc::Receiver<std::result::Result<(), wgpu::BufferAsyncError>>,
}

fn create_stack_gpu_slot(
    device: &wgpu::Device,
    bind_layout: &wgpu::BindGroupLayout,
    params: &Params,
    input_bytes: usize,
    mask_buffer_bytes: usize,
    output_bytes: usize,
    counter: &wgpu::Buffer,
    flying_mask: &wgpu::Buffer,
) -> StackGpuSlot {
    let frames = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("stack-frames-tile"),
        size: input_bytes as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let masks = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("stack-masks-tile"),
        size: mask_buffer_bytes as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let output = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("stack-output-tile"),
        size: output_bytes as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let staging = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("stack-readback-tile"),
        size: output_bytes as u64,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let params = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("stack-params"),
        contents: bytemuck::cast_slice(&[*params]),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("stack-bind-group"),
        layout: bind_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: frames.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: output.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: params.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: masks.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: counter.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: flying_mask.as_entire_binding(),
            },
        ],
    });
    StackGpuSlot {
        frames,
        masks,
        output,
        staging,
        params,
        bind_group,
    }
}

fn complete_stack_tile(
    device: &wgpu::Device,
    staging: &wgpu::Buffer,
    pending: PendingTile,
    output_data: &mut [f32],
) -> Result<f32> {
    let start = std::time::Instant::now();
    device.poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: None,
    })?;
    pending
        .receiver
        .recv()
        .context("stack readback channel closed")??;
    let slice = staging.slice(..pending.output_bytes);
    let mapped = slice
        .get_mapped_range()
        .context("failed to map stack output tile")?;
    let tile_data = bytemuck::cast_slice::<u8, f32>(&mapped);
    output_data[pending.start_pixel * 4..pending.end_pixel * 4].copy_from_slice(tile_data);
    drop(mapped);
    staging.unmap();
    Ok(start.elapsed().as_secs_f32() * 1000.0)
}

/// Flying-object rejection counts by class (Nebulb METEOR/SATELLITE/GHOST).
#[derive(Clone, Copy, Debug, Default)]
pub struct FlyingCounts {
    pub total: u32,
    pub meteor: u32,
    pub satellite: u32,
    pub ghost: u32,
}

/// Flying rejection result: counts plus a full-resolution mask (255 = rejected).
#[derive(Clone, Debug, Default)]
pub struct FlyingResult {
    pub counts: FlyingCounts,
    pub mask: Vec<u32>,
}

/// Flying-object rejection settings for sky stacking (Nebulb `FlyingObjects`).
#[derive(Clone, Copy, Debug)]
pub struct FlyingSettings {
    pub enabled: bool,
    pub sensitivity: f32,
}

impl Default for FlyingSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            sensitivity: 2.0,
        }
    }
}

/// Star-trail settings (Nebulb `StarTrails`, inferred semantics).
/// `fading` applies a progressive fade-in envelope over frame position in the
/// max-per-channel trail composition; `fading_method` 0 = linear, 1 = cosine.
#[derive(Clone, Copy, Debug)]
pub struct TrailSettings {
    pub fading: bool,
    pub fading_method: u32,
}

impl Default for TrailSettings {
    fn default() -> Self {
        Self {
            fading: false,
            fading_method: 0,
        }
    }
}

/// Light-pollution settings (Nebulb `LightPollution`, inferred semantics).
/// `reduction` 0..5 (step .02), `gain` -100..+100, `uniformity` 0..100;
/// `advanced` selects the estimation method (Óptimo=false, Avanzado=true);
/// when advanced, `density` 0..100 (step 25) and `adaptability` 1..5 tune the
/// adaptive surface grid/blur.
#[derive(Clone, Copy, Debug)]
pub struct LpSettings {
    pub reduction: f32,
    pub gain: f32,
    pub uniformity: f32,
    pub advanced: bool,
    pub density: f32,
    pub adaptability: f32,
}

impl Default for LpSettings {
    fn default() -> Self {
        Self {
            reduction: 0.0,
            gain: 0.0,
            uniformity: 0.0,
            advanced: false,
            density: 0.0,
            adaptability: 1.0,
        }
    }
}

/// Sampled mean luminance of a frame (subsampled for speed).
fn frame_mean_luminance(frame: &Frame) -> f32 {
    let pixel_count = (frame.width as usize) * (frame.height as usize);
    if pixel_count == 0 {
        return 0.0;
    }
    let target = 4096.min(pixel_count);
    let stride = (pixel_count / target).max(1);
    let mut sum = 0.0;
    let mut count = 0usize;
    let mut idx = 0usize;
    while idx < pixel_count {
        let base = idx * 4;
        sum += 0.2126 * frame.pixels[base]
            + 0.7152 * frame.pixels[base + 1]
            + 0.0722 * frame.pixels[base + 2];
        count += 1;
        idx += stride;
    }
    if count == 0 {
        return 0.0;
    }
    sum / count as f32
}

/// Mean luminance over sky pixels (mask > 0.5), subsampled.
fn sky_mean_luminance(frame: &Frame, mask: &[f32]) -> f32 {
    let pixel_count = (frame.width as usize) * (frame.height as usize);
    if pixel_count == 0 || mask.len() != pixel_count {
        return 0.0;
    }
    let target = 4096.min(pixel_count);
    let stride = (pixel_count / target).max(1);
    let mut sum = 0.0;
    let mut count = 0usize;
    let mut idx = 0usize;
    while idx < pixel_count {
        if mask[idx] > 0.5 {
            let base = idx * 4;
            sum += 0.2126 * frame.pixels[base]
                + 0.7152 * frame.pixels[base + 1]
                + 0.0722 * frame.pixels[base + 2];
            count += 1;
        }
        idx += stride;
    }
    if count == 0 {
        return 0.0;
    }
    sum / count as f32
}
pub struct GpuContext {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    pub adapter_info: String,
    develop_bind_layout: wgpu::BindGroupLayout,
    develop_pipeline: wgpu::ComputePipeline,
    lp_bind_layout: wgpu::BindGroupLayout,
    lp_pipeline: wgpu::ComputePipeline,
    fill_bind_layout: wgpu::BindGroupLayout,
    fill_pipeline: wgpu::ComputePipeline,
    stray_bind_layout: wgpu::BindGroupLayout,
    stray_pipeline: wgpu::ComputePipeline,
    glow_bind_layout: wgpu::BindGroupLayout,
    glow_pipeline_h: wgpu::ComputePipeline,
    glow_pipeline_v: wgpu::ComputePipeline,
    master_bind_layout: wgpu::BindGroupLayout,
    master_pipeline: wgpu::ComputePipeline,
}

impl GpuContext {
    /// Initialize wgpu (blocking). Returns None if no adapter is available.
    pub fn new() -> Result<Option<Self>> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::all(),
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: false,
            apply_limit_buckets: false,
        }))
        .context("no GPU adapter found")?;

        let info = adapter.get_info();
        let adapter_info = format!("{} ({:?})", info.name, info.backend);

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("nebula-device"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::default(),
            trace: wgpu::Trace::Off,
        }))
        .context("failed to request GPU device")?;
        let (develop_bind_layout, develop_pipeline) = create_develop_pipeline(&device);
        let (lp_bind_layout, lp_pipeline) = create_lp_pipeline(&device);
        let (fill_bind_layout, fill_pipeline) = create_fill_pipeline(&device);
        let (stray_bind_layout, stray_pipeline) = create_stray_pipeline(&device);
        let (glow_bind_layout, glow_pipeline_h, glow_pipeline_v) = create_glow_pipeline(&device);
        let (master_bind_layout, master_pipeline) = create_master_pipeline(&device);

        Ok(Some(Self {
            device,
            queue,
            adapter_info,
            develop_bind_layout,
            develop_pipeline,
            lp_bind_layout,
            lp_pipeline,
            fill_bind_layout,
            fill_pipeline,
            stray_bind_layout,
            stray_pipeline,
            glow_bind_layout,
            glow_pipeline_h,
            glow_pipeline_v,
            master_bind_layout,
            master_pipeline,
        }))
    }

    /// Stack aligned sky frames with robust clipping, or compose unaligned trails.
    pub fn stack(
        &self,
        frames: &[Frame],
        sigma: f32,
        mode: crate::stacking::StackMode,
        ground_mask: Option<crate::stacking::GroundMask>,
        flying: &FlyingSettings,
        trails: &TrailSettings,
    ) -> Result<(Frame, StackTimings, FlyingResult)> {
        self.stack_inner(frames, sigma, mode, ground_mask, flying, trails, None)
    }

    fn stack_inner(
        &self,
        frames: &[Frame],
        sigma: f32,
        mode: crate::stacking::StackMode,
        ground_mask: Option<crate::stacking::GroundMask>,
        flying: &FlyingSettings,
        trails: &TrailSettings,
        max_tile_pixels: Option<usize>,
    ) -> Result<(Frame, StackTimings, FlyingResult)> {
        anyhow::ensure!(!frames.is_empty(), "no frames to stack");
        anyhow::ensure!(sigma.is_finite() && sigma > 0.0, "sigma must be positive");
        anyhow::ensure!(
            flying.sensitivity.is_finite() && flying.sensitivity > 0.0,
            "flying sensitivity must be positive"
        );
        let width = frames[0].width;
        let height = frames[0].height;
        let pixel_count = (width as usize)
            .checked_mul(height as usize)
            .context("image dimensions overflow")?;
        anyhow::ensure!(pixel_count > 0, "frame dimensions must be non-zero");
        let frame_count = u32::try_from(frames.len()).context("too many frames to stack")?;
        let alignment_start = std::time::Instant::now();
        let transforms =
            crate::stacking::estimate_transforms(frames, mode == crate::stacking::StackMode::Sky)?;
        let alignment_ms = alignment_start.elapsed().as_secs_f32() * 1000.0;

        let limits = self.device.limits();
        let max_storage_bytes = limits.max_storage_buffer_binding_size as usize;
        let max_buffer_bytes =
            usize::try_from(limits.max_buffer_size).context("GPU buffer limit is too large")?;
        let max_bindable_bytes = max_storage_bytes.min(max_buffer_bytes);
        let frame_count_usize = frame_count as usize;
        let bytes_per_pixel = frame_count_usize
            .checked_mul(std::mem::size_of::<[f32; 4]>())
            .context("frame count overflows GPU input size")?;
        let input_capacity = max_bindable_bytes / bytes_per_pixel;
        let output_capacity = max_bindable_bytes / std::mem::size_of::<[f32; 4]>();
        let mask_bindable_bytes = max_storage_bytes.min(max_buffer_bytes);
        let mask_capacity = mask_bindable_bytes
            .saturating_mul(8)
            .checked_div(frame_count_usize)
            .unwrap_or(0);
        let dispatch_capacity = limits.max_compute_workgroups_per_dimension as usize * 256;
        let mut tile_capacity = pixel_count
            .min(input_capacity)
            .min(output_capacity)
            .min(mask_capacity)
            .min(dispatch_capacity);
        if tile_capacity >= 32 {
            tile_capacity -= tile_capacity % 32;
        }
        if let Some(max_tile_pixels) = max_tile_pixels {
            anyhow::ensure!(max_tile_pixels > 0, "tile pixel limit must be positive");
            tile_capacity = tile_capacity.min(max_tile_pixels);
        }
        anyhow::ensure!(
            tile_capacity > 0,
            "GPU buffer limits cannot hold one pixel for this frame count"
        );

        let input_bytes = tile_capacity
            .checked_mul(bytes_per_pixel)
            .context("GPU tile size overflow")?;
        let output_bytes = tile_capacity
            .checked_mul(std::mem::size_of::<[f32; 4]>())
            .context("GPU output tile size overflow")?;
        let mask_words_capacity = tile_capacity.div_ceil(32);
        let mask_buffer_bytes = frame_count_usize
            .checked_mul(mask_words_capacity)
            .and_then(|words| words.checked_mul(std::mem::size_of::<u32>()))
            .context("GPU mask tile size overflow")?;
        anyhow::ensure!(
            mask_buffer_bytes <= mask_bindable_bytes,
            "GPU mask tile exceeds storage-buffer limits"
        );
        let mut input_data = Vec::with_capacity(input_bytes / std::mem::size_of::<f32>());
        let mut input_masks = Vec::with_capacity(mask_buffer_bytes / 4);
        let mut output_mask = vec![0; pixel_count.div_ceil(32)];
        let mut output_data = vec![
            0.0;
            pixel_count
                .checked_mul(4)
                .context("output image size overflow")?
        ];

        let mode_value = match mode {
            crate::stacking::StackMode::Sky => 0,
            crate::stacking::StackMode::Trails => 1,
            crate::stacking::StackMode::Complete => 0,
        };
        let flying_enabled = u32::from(flying.enabled);
        let flying_sensitivity = flying.sensitivity;
        let fading_enabled = u32::from(trails.fading);
        let fading_method = trails.fading_method;
        let initial_params = Params {
            num_frames: frame_count,
            sigma,
            mask_words_per_frame: mask_words_capacity as u32,
            mode: mode_value,
            tile_pixels: tile_capacity as u32,
            flying_enabled,
            flying_sensitivity,
            fading_enabled,
            fading_method,
            _padding: 0,
        };
        let shader = self
            .device
            .create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("stack-shader"),
                source: wgpu::ShaderSource::Wgsl(include_str!("shaders/stack.wgsl").into()),
            });

        let bind_layout = self
            .device
            .create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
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
                    wgpu::BindGroupLayoutEntry {
                        binding: 3,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: true },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 4,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: false },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 5,
                        visibility: wgpu::ShaderStages::COMPUTE,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Storage { read_only: false },
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                ],
            });

        let pipeline_layout = self
            .device
            .create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("stack-layout"),
                bind_group_layouts: &[Some(&bind_layout)],
                ..Default::default()
            });

        let pipeline = self
            .device
            .create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some("stack-pipeline"),
                layout: Some(&pipeline_layout),
                module: &shader,
                entry_point: Some("main"),
                compilation_options: Default::default(),
                cache: None,
            });

        let counter_buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("stack-flying-counter"),
                contents: bytemuck::cast_slice(&[0u32; 4]),
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST,
            });
        // Flying rejection mask (255 = rejected pixel), one u32 per pixel.
        let mask_bytes = pixel_count * 4;
        let flying_mask_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("stack-flying-mask"),
            size: mask_bytes as u64,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        // Reset counters/mask per stack call (buffers persist in GpuContext).
        {
            let mut clear = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("stack-flying-clear"),
                });
            clear.clear_buffer(&counter_buf, 0, Some(16));
            clear.clear_buffer(&flying_mask_buf, 0, Some(mask_bytes as u64));
            self.queue.submit(Some(clear.finish()));
        }
        let slots = (0..STACK_READBACK_RING_SIZE)
            .map(|_| {
                create_stack_gpu_slot(
                    &self.device,
                    &bind_layout,
                    &initial_params,
                    input_bytes,
                    mask_buffer_bytes,
                    output_bytes,
                    &counter_buf,
                    &flying_mask_buf,
                )
            })
            .collect::<Vec<_>>();
        let mut pending_tiles = (0..STACK_READBACK_RING_SIZE)
            .map(|_| None)
            .collect::<Vec<Option<PendingTile>>>();
        let mut timings = StackTimings {
            alignment_ms,
            ..Default::default()
        };

        let mut start_pixel = 0;
        let mut tile_index = 0;
        while start_pixel < pixel_count {
            let slot_index = tile_index % STACK_READBACK_RING_SIZE;
            if let Some(pending) = pending_tiles[slot_index].take() {
                timings.gpu_wait_readback_ms += complete_stack_tile(
                    &self.device,
                    &slots[slot_index].staging,
                    pending,
                    &mut output_data,
                )?;
            }
            let end_pixel = (start_pixel + tile_capacity).min(pixel_count);
            let tile_pixels = end_pixel - start_pixel;
            let preparation_start = std::time::Instant::now();
            crate::stacking::prepare_tile(
                frames,
                &transforms,
                start_pixel,
                end_pixel,
                &mut input_data,
                &mut input_masks,
                &mut output_mask,
            )?;
            let slot = &slots[slot_index];
            self.queue
                .write_buffer(&slot.frames, 0, bytemuck::cast_slice(&input_data));
            self.queue
                .write_buffer(&slot.masks, 0, bytemuck::cast_slice(&input_masks));
            let tile_params = Params {
                num_frames: frame_count,
                sigma,
                mask_words_per_frame: tile_pixels.div_ceil(32) as u32,
                mode: mode_value,
                tile_pixels: tile_pixels as u32,
                flying_enabled,
                flying_sensitivity,
                fading_enabled,
                fading_method,
                _padding: 0,
            };
            self.queue
                .write_buffer(&slot.params, 0, bytemuck::cast_slice(&[tile_params]));

            let tile_output_bytes = (tile_pixels * 4 * std::mem::size_of::<f32>()) as u64;
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("stack-tile-encoder"),
                });
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("stack-tile-pass"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &slot.bind_group, &[]);
                pass.dispatch_workgroups(tile_pixels.div_ceil(256) as u32, 1, 1);
            }
            encoder.copy_buffer_to_buffer(&slot.output, 0, &slot.staging, 0, tile_output_bytes);
            self.queue.submit(Some(encoder.finish()));

            let slice = slot.staging.slice(..tile_output_bytes);
            let (tx, rx) = std::sync::mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |result| {
                let _ = tx.send(result);
            });
            timings.cpu_pack_queue_ms += preparation_start.elapsed().as_secs_f32() * 1000.0;
            pending_tiles[slot_index] = Some(PendingTile {
                start_pixel,
                end_pixel,
                output_bytes: tile_output_bytes,
                receiver: rx,
            });
            start_pixel = end_pixel;
            tile_index += 1;
        }

        for (slot_index, pending) in pending_tiles.into_iter().enumerate() {
            if let Some(pending) = pending {
                timings.gpu_wait_readback_ms += complete_stack_tile(
                    &self.device,
                    &slots[slot_index].staging,
                    pending,
                    &mut output_data,
                )?;
            }
        }

        let output_valid_mask = if crate::stacking::mask_is_full(&output_mask, pixel_count) {
            None
        } else {
            Some(output_mask)
        };
        let mut result = Frame::new(width, height, output_data)?.with_valid_mask(output_valid_mask);
        if let Some(mask) = ground_mask {
            crate::stacking::freeze_ground(&mut result, &frames[0], mask)?;
        }

        // Read back the flying-object counters and rejection mask.
        let flying_result = if flying.enabled {
            let counter_staging = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("stack-counter-staging"),
                size: 16,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let mask_staging = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("stack-flying-mask-staging"),
                size: mask_bytes as u64,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("stack-counter-encoder"),
                });
            encoder.copy_buffer_to_buffer(&counter_buf, 0, &counter_staging, 0, 16);
            encoder.copy_buffer_to_buffer(&flying_mask_buf, 0, &mask_staging, 0, mask_bytes as u64);
            self.queue.submit(Some(encoder.finish()));
            let counter_slice = counter_staging.slice(..16);
            let mask_slice = mask_staging.slice(..(mask_bytes as u64));
            let (tx, rx) = std::sync::mpsc::channel();
            let tx2 = tx.clone();
            counter_slice.map_async(wgpu::MapMode::Read, move |result| {
                let _ = tx.send(result);
            });
            mask_slice.map_async(wgpu::MapMode::Read, move |result| {
                let _ = tx2.send(result);
            });
            self.device.poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            })?;
            rx.recv().context("counter readback channel closed")??;
            rx.recv().context("mask readback channel closed")??;
            let data = counter_slice
                .get_mapped_range()
                .context("failed to map counter")?;
            let values = bytemuck::cast_slice::<u8, u32>(&data);
            let counts = FlyingCounts {
                total: values[0],
                meteor: values[1],
                satellite: values[2],
                ghost: values[3],
            };
            drop(data);
            counter_staging.unmap();
            let mask_data = mask_slice
                .get_mapped_range()
                .context("failed to map mask")?;
            let mask_values = bytemuck::cast_slice::<u8, u32>(&mask_data);
            let mask = mask_values[..pixel_count].to_vec();
            drop(mask_data);
            mask_staging.unmap();
            FlyingResult { counts, mask }
        } else {
            FlyingResult::default()
        };
        Ok((result, timings, flying_result))
    }

    /// Develop stretch: apply a levels/stretch curve to a single frame.
    /// `black`/`white` are 0..1 levels; `gamma` is the gamma correction.
    /// `gains` are the white-balance multipliers [R, G, B]; alpha is left intact.
    pub fn develop(
        &self,
        frame: &Frame,
        black: f32,
        white: f32,
        gamma: f32,
        gains: [f32; 3],
        vignette: f32,
    ) -> Result<Frame> {
        self.develop_inner(frame, black, white, gamma, gains, vignette, None)
    }

    fn develop_inner(
        &self,
        frame: &Frame,
        black: f32,
        white: f32,
        gamma: f32,
        gains: [f32; 3],
        vignette: f32,
        max_tile_pixels: Option<usize>,
    ) -> Result<Frame> {
        let width = frame.width;
        let height = frame.height;
        let pixel_count = (width as usize)
            .checked_mul(height as usize)
            .context("image dimensions overflow")?;
        let limits = self.device.limits();
        let tile_capacity = develop_tile_capacity(&limits, pixel_count, max_tile_pixels)?;
        let tile_capacity_u32 =
            u32::try_from(tile_capacity).context("develop tile exceeds shader dimensions")?;
        let tile_bytes = tile_capacity
            .checked_mul(std::mem::size_of::<[f32; 4]>())
            .context("develop tile size overflow")?;

        let input_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("develop-in-tile"),
            size: tile_bytes as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let output_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("develop-out"),
            size: tile_bytes as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let output_staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("develop-staging-tile"),
            size: tile_bytes as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let params = DevelopParams {
            width: tile_capacity_u32,
            height: 1,
            black,
            white,
            gamma,
            gain_r: gains[0],
            gain_g: gains[1],
            gain_b: gains[2],
            vignette,
            img_width: frame.width,
            img_height: frame.height,
            start_pixel: 0,
        };
        let params_buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("develop-params"),
                contents: bytemuck::cast_slice(&[params]),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });

        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("develop-bind-group"),
            layout: &self.develop_bind_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: input_buf.as_entire_binding(),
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

        let mut output = vec![0.0; frame.pixels.len()];
        let mut start_pixel = 0usize;
        while start_pixel < pixel_count {
            let end_pixel = (start_pixel + tile_capacity).min(pixel_count);
            let tile_pixels = end_pixel - start_pixel;
            let tile_width =
                u32::try_from(tile_pixels).context("develop tile exceeds shader dimensions")?;
            let tile_byte_count = tile_pixels
                .checked_mul(std::mem::size_of::<[f32; 4]>())
                .context("develop tile size overflow")?;
            let input_start = start_pixel * 4;
            let input_end = end_pixel * 4;
            self.queue.write_buffer(
                &input_buf,
                0,
                bytemuck::cast_slice(&frame.pixels[input_start..input_end]),
            );
            let tile_params = DevelopParams {
                width: tile_width,
                height: 1,
                black,
                white,
                gamma,
                gain_r: gains[0],
                gain_g: gains[1],
                gain_b: gains[2],
                vignette,
                img_width: frame.width,
                img_height: frame.height,
                start_pixel: start_pixel as u32,
            };
            self.queue
                .write_buffer(&params_buf, 0, bytemuck::cast_slice(&[tile_params]));

            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("develop-tile-encoder"),
                });
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("develop-tile-pass"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.develop_pipeline);
                pass.set_bind_group(0, &bind_group, &[]);
                pass.dispatch_workgroups(tile_width.div_ceil(256), 1, 1);
            }
            encoder.copy_buffer_to_buffer(
                &output_buf,
                0,
                &output_staging,
                0,
                tile_byte_count as u64,
            );
            self.queue.submit(Some(encoder.finish()));

            let slice = output_staging.slice(..tile_byte_count as u64);
            let (tx, rx) = std::sync::mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |result| {
                let _ = tx.send(result);
            });
            self.device.poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            })?;
            rx.recv().context("develop readback channel closed")??;
            let data = slice
                .get_mapped_range()
                .context("failed to map develop tile")?;
            output[input_start..input_end].copy_from_slice(bytemuck::cast_slice(&data));
            drop(data);
            output_staging.unmap();
            start_pixel = end_pixel;
        }

        Frame::new(width, height, output)
    }

    /// Light-pollution reduction: estimate a smooth background surface over the
    /// frame and subtract it scaled by `reduction` (0..5, Nebulb `GetLightPollutionReductionMax`).
    /// Runs entirely on the GPU in banded passes; alpha (coverage) is left intact.
    pub fn reduce_light_pollution(
        &self,
        frame: &Frame,
        settings: &LpSettings,
        sky_mask: Option<&[u8]>,
    ) -> Result<Frame> {
        anyhow::ensure!(
            settings.reduction.is_finite() && (0.0..=5.0).contains(&settings.reduction),
            "reduction must be in 0..=5"
        );
        if settings.reduction <= 0.0 {
            return Ok(frame.clone());
        }
        let width = frame.width;
        let height = frame.height;
        let pixel_count = (width as usize)
            .checked_mul(height as usize)
            .context("image dimensions overflow")?;
        let limits = self.device.limits();
        let tile_capacity = develop_tile_capacity(&limits, pixel_count, None)?;
        // Nebulb estimation: Óptimo uses the default 16px grid; Avanzado tunes the
        // grid from `density` (finer = smaller blocks) and the blur from
        // `adaptability`. Both inferred.
        let block_size = if settings.advanced {
            (32.0 - settings.density / 4.0).clamp(4.0, 32.0) as u32
        } else {
            16u32
        };
        let grid_w = width.div_ceil(block_size);
        let grid_h = height.div_ceil(block_size);
        let grid_floats = (grid_w as usize)
            .checked_mul(grid_h as usize)
            .context("block grid overflow")?;
        let grid_bytes = grid_floats
            .checked_mul(3 * std::mem::size_of::<f32>())
            .context("grid size overflow")?;
        // Gain scales the reduction strength linearly (±100 -> 0..2x).
        // Reduction level (0..5 -> 0..1) subtracts the LP surface.
        let reduction_k = (settings.reduction / 5.0).max(0.0);
        // Gain brightens/darkens the sky after reduction (Nebulb: like exposure).
        let gain_factor = (1.0 + settings.gain / 100.0).max(0.0);
        // Uniformity blends sky luminance toward the sky mean (0..1).
        let uniformity = (settings.uniformity / 100.0).clamp(0.0, 1.0);
        // Uniformity target: mean luminance of the sky (brightens dark sky zones).
        // Sky mask weights (1 = sky, 0 = ground); fallback: whole image as sky.
        let mask_weights: Vec<f32> = match sky_mask {
            Some(m) if m.len() == pixel_count => {
                m.iter().map(|&v| v as f32 / 255.0).collect()
            }
            // No valid sky mask: skip LP instead of treating the whole frame as
            // sky, which would darken everything and erase the photo.
            _ => return Ok(frame.clone()),
        };
        let uniform_lum = sky_mean_luminance(frame, &mask_weights);
        let blur_radius = if settings.advanced {
            (settings.adaptability as u32 * 4).clamp(1, 64)
        } else {
            (grid_w as usize / 4).clamp(4, 64) as u32
        };

        // Band rows: whole blocks, sized to the tile pixel budget.
        let rows_per_tile = tile_capacity / (width as usize).max(1);
        let mut band_rows = (rows_per_tile / (block_size as usize)).max(1) * (block_size as usize);
        band_rows = band_rows.min(height as usize);
        let band_pixels = band_rows * (width as usize);
        let band_bytes = band_pixels
            .checked_mul(std::mem::size_of::<[f32; 4]>())
            .context("band size overflow")?;

        let blocks_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lp-blocks"),
            size: grid_bytes as u64,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let temp_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lp-temp"),
            size: grid_bytes as u64,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let surface_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lp-surface"),
            size: grid_bytes as u64,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let input_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lp-in-band"),
            size: band_bytes as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let output_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lp-out-band"),
            size: band_bytes as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let staging_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lp-staging-band"),
            size: band_bytes as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mask_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lp-mask"),
            size: (pixel_count * std::mem::size_of::<f32>()) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.queue
            .write_buffer(&mask_buf, 0, bytemuck::cast_slice(&mask_weights));

        let params_buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("lp-params"),
                contents: bytemuck::cast_slice(&[LpParams {
                    width,
                    height,
                    block_size,
                    grid_w,
                    grid_h,
                    reduction_k,
                    blur_radius,
                    stage: 0,
                    band_row0: 0,
                    band_rows: band_rows as u32,
                    uniformity,
                    uniform_lum,
                    gain_factor,
                }]),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });

        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("lp-bind-group"),
            layout: &self.lp_bind_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: input_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: blocks_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: temp_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: surface_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: params_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 5,
                    resource: output_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 6,
                    resource: mask_buf.as_entire_binding(),
                },
            ],
        });

        let mut output = vec![0.0; frame.pixels.len()];
        let mut row0 = 0usize;
        // Phase A: per-band block means.
        while row0 < height as usize {
            let rows = band_rows.min(height as usize - row0);
            let band_pixels = rows * (width as usize);
            let start = row0 * (width as usize) * 4;
            self.queue.write_buffer(
                &input_buf,
                0,
                bytemuck::cast_slice(&frame.pixels[start..start + band_pixels * 4]),
            );
            let p = LpParams {
                width,
                height,
                block_size,
                grid_w,
                grid_h,
                reduction_k,
                blur_radius,
                stage: 0,
                band_row0: row0 as u32,
                band_rows: rows as u32,
                uniformity,
                uniform_lum,
                gain_factor,
            };
            self.queue
                .write_buffer(&params_buf, 0, bytemuck::cast_slice(&[p]));
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("lp-encoder"),
                });
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("lp-blocks-pass"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.lp_pipeline);
                pass.set_bind_group(0, &bind_group, &[]);
                pass.dispatch_workgroups(((rows as u32 / block_size) * grid_w).div_ceil(256), 1, 1);
            }
            self.queue.submit(Some(encoder.finish()));
            row0 += rows;
        }

        // Phase B: blur the full grid (two separable dispatches).
        let grid_dispatch = (grid_w as u32 * grid_h as u32).div_ceil(256);
        for stage in [1u32, 2u32] {
            let p = LpParams {
                width,
                height,
                block_size,
                grid_w,
                grid_h,
                reduction_k,
                blur_radius,
                stage,
                band_row0: 0,
                band_rows: 0,
                uniformity,
                uniform_lum,
                gain_factor,
            };
            self.queue
                .write_buffer(&params_buf, 0, bytemuck::cast_slice(&[p]));
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("lp-encoder"),
                });
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("lp-blur-pass"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.lp_pipeline);
                pass.set_bind_group(0, &bind_group, &[]);
                pass.dispatch_workgroups(grid_dispatch, 1, 1);
            }
            self.queue.submit(Some(encoder.finish()));
        }

        // Phase C: apply per band and read back.
        row0 = 0;
        while row0 < height as usize {
            let rows = band_rows.min(height as usize - row0);
            let band_pixels = rows * (width as usize);
            let band_byte_count = band_pixels
                .checked_mul(std::mem::size_of::<[f32; 4]>())
                .context("band overflow")?;
            let start = row0 * (width as usize) * 4;
            self.queue.write_buffer(
                &input_buf,
                0,
                bytemuck::cast_slice(&frame.pixels[start..start + band_pixels * 4]),
            );
            let p = LpParams {
                width,
                height,
                block_size,
                grid_w,
                grid_h,
                reduction_k,
                blur_radius,
                stage: 3,
                band_row0: row0 as u32,
                band_rows: rows as u32,
                uniformity,
                uniform_lum,
                gain_factor,
            };
            self.queue
                .write_buffer(&params_buf, 0, bytemuck::cast_slice(&[p]));
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("lp-encoder"),
                });
            {
                let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("lp-apply-pass"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&self.lp_pipeline);
                pass.set_bind_group(0, &bind_group, &[]);
                pass.dispatch_workgroups(band_pixels.div_ceil(256) as u32, 1, 1);
            }
            encoder.copy_buffer_to_buffer(&output_buf, 0, &staging_buf, 0, band_byte_count as u64);
            self.queue.submit(Some(encoder.finish()));

            let slice = staging_buf.slice(..band_byte_count as u64);
            let (tx, rx) = std::sync::mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |result| {
                let _ = tx.send(result);
            });
            self.device.poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            })?;
            rx.recv().context("lp readback channel closed")??;
            let data = slice.get_mapped_range().context("failed to map lp band")?;
            output[start..start + band_pixels * 4].copy_from_slice(bytemuck::cast_slice(&data));
            drop(data);
            staging_buf.unmap();
            row0 += rows;
        }

        Frame::new(width, height, output)
    }

    /// Fill flying-object gaps in a trail frame (Nebulb FillGaps/GapSize, inferred).
    /// Rejected pixels (mask >= 200) copy the nearest bright non-rejected neighbor
    /// within `gap_size` pixels; everything else is copied unchanged.
    pub fn fill_gaps(&self, frame: &Frame, mask: &[u32], gap_size: u32) -> Result<Frame> {
        anyhow::ensure!(frame.width > 0 && frame.height > 0, "empty frame");
        anyhow::ensure!(
            mask.len() == (frame.width as usize) * (frame.height as usize),
            "mask size mismatch"
        );
        anyhow::ensure!((1..=8).contains(&gap_size), "gap_size must be 1..=8");
        let width = frame.width;
        let height = frame.height;
        let pixel_count = (width as usize)
            .checked_mul(height as usize)
            .context("image dimensions overflow")?;
        let frame_bytes = pixel_count
            .checked_mul(4)
            .and_then(|v| v.checked_mul(4))
            .context("frame size overflow")?;
        let mask_bytes = pixel_count.checked_mul(4).context("mask size overflow")?;

        let input_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fill-input"),
            size: frame_bytes as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mask_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fill-mask"),
            size: mask_bytes as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let output_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fill-output"),
            size: frame_bytes as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let staging_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fill-staging"),
            size: frame_bytes as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.queue
            .write_buffer(&input_buf, 0, bytemuck::cast_slice(&frame.pixels));
        self.queue
            .write_buffer(&mask_buf, 0, bytemuck::cast_slice(mask));

        let params_buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("fill-params"),
                contents: bytemuck::cast_slice(&[FillParams {
                    width,
                    height,
                    gap_size,
                    _pad: 0,
                }]),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("fill-bind-group"),
            layout: &self.fill_bind_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: input_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: mask_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: output_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: params_buf.as_entire_binding(),
                },
            ],
        });

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("fill-encoder"),
            });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("fill-pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.fill_pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(pixel_count.div_ceil(256) as u32, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&output_buf, 0, &staging_buf, 0, frame_bytes as u64);
        self.queue.submit(Some(encoder.finish()));

        let slice = staging_buf.slice(..(frame_bytes as u64));
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
        self.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        })?;
        rx.recv().context("fill readback channel closed")??;
        let data = slice
            .get_mapped_range()
            .context("failed to map fill output")?;
        let mut output = vec![0.0f32; pixel_count * 4];
        output.copy_from_slice(bytemuck::cast_slice::<u8, f32>(&data));
        drop(data);
        staging_buf.unmap();

        Frame::new(width, height, output)
    }

    /// Nebulb StarTrails AutoStrayLightDetection (inferred): suppress isolated
    /// bright outliers relative to the local neighbourhood mean.
    pub fn suppress_stray_light(&self, frame: &Frame, factor: f32) -> Result<Frame> {
        anyhow::ensure!(frame.width > 0 && frame.height > 0, "empty frame");
        anyhow::ensure!(
            factor.is_finite() && factor > 0.0,
            "factor must be positive"
        );
        let width = frame.width;
        let height = frame.height;
        let pixel_count = (width as usize)
            .checked_mul(height as usize)
            .context("image dimensions overflow")?;
        let frame_bytes = pixel_count
            .checked_mul(4)
            .and_then(|v| v.checked_mul(4))
            .context("frame size overflow")?;

        let input_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("stray-input"),
            size: frame_bytes as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let output_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("stray-output"),
            size: frame_bytes as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let staging_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("stray-staging"),
            size: frame_bytes as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.queue
            .write_buffer(&input_buf, 0, bytemuck::cast_slice(&frame.pixels));

        let params_buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("stray-params"),
                contents: bytemuck::cast_slice(&[StrayParams {
                    width,
                    height,
                    factor,
                    _pad: 0.0,
                }]),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("stray-bind-group"),
            layout: &self.stray_bind_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: input_buf.as_entire_binding(),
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

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("stray-encoder"),
            });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("stray-pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.stray_pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(pixel_count.div_ceil(256) as u32, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&output_buf, 0, &staging_buf, 0, frame_bytes as u64);
        self.queue.submit(Some(encoder.finish()));

        let slice = staging_buf.slice(..(frame_bytes as u64));
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
        self.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        })?;
        rx.recv().context("stray readback channel closed")??;
        let data = slice
            .get_mapped_range()
            .context("failed to map stray output")?;
        let mut output = vec![0.0f32; pixel_count * 4];
        output.copy_from_slice(bytemuck::cast_slice::<u8, f32>(&data));
        drop(data);
        staging_buf.unmap();

        Frame::new(width, height, output)
    }

    /// Trail glow (Nebulb "Resplandor"): adds a halo proportional to trail
    /// intensity via separable blur. `strength` 0..1 scales the halo; `radius`
    /// is the blur kernel half-width in pixels.
    pub fn trail_glow(&self, frame: &Frame, strength: f32, radius: u32) -> Result<Frame> {
        anyhow::ensure!(frame.width > 0 && frame.height > 0, "empty frame");
        anyhow::ensure!(strength.is_finite() && strength >= 0.0, "strength must be >= 0");
        anyhow::ensure!(radius >= 1 && radius <= 32, "radius must be 1..=32");
        if strength == 0.0 {
            return Ok(frame.clone());
        }
        let width = frame.width;
        let height = frame.height;
        let pixel_count = (width as usize)
            .checked_mul(height as usize)
            .context("image dimensions overflow")?;
        let frame_bytes = pixel_count
            .checked_mul(4)
            .and_then(|v| v.checked_mul(4))
            .context("frame size overflow")?;

        let input_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("glow-input"),
            size: frame_bytes as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let temp_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("glow-temp"),
            size: frame_bytes as u64,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        let output_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("glow-output"),
            size: frame_bytes as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let staging_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("glow-staging"),
            size: frame_bytes as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.queue
            .write_buffer(&input_buf, 0, bytemuck::cast_slice(&frame.pixels));

        let params_buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("glow-params"),
                contents: bytemuck::cast_slice(&[TrailGlowParams {
                    width,
                    height,
                    radius,
                    strength,
                }]),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("glow-bind-group"),
            layout: &self.glow_bind_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: input_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: temp_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: params_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: output_buf.as_entire_binding(),
                },
            ],
        });

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("glow-encoder"),
            });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("glow-pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.glow_pipeline_h);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(pixel_count.div_ceil(256) as u32, 1, 1);
            pass.set_pipeline(&self.glow_pipeline_v);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(pixel_count.div_ceil(256) as u32, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&output_buf, 0, &staging_buf, 0, frame_bytes as u64);
        self.queue.submit(Some(encoder.finish()));

        let slice = staging_buf.slice(..(frame_bytes as u64));
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
        self.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        })?;
        rx.recv().context("glow readback channel closed")??;
        let data = slice
            .get_mapped_range()
            .context("failed to map glow output")?;
        let mut output = vec![0.0f32; pixel_count * 4];
        output.copy_from_slice(bytemuck::cast_slice::<u8, f32>(&data));
        drop(data);
        staging_buf.unmap();

        Frame::new(width, height, output)
    }

    /// Master-image fusion (Nebulb "imagen maestra"): the master frame replaces
    /// the stack below the horizon with a feathered transition.
    pub fn composite_master(
        &self,
        stack: &Frame,
        master: &Frame,
        horizon: f32,
        feather: f32,
    ) -> Result<Frame> {
        anyhow::ensure!(stack.width == master.width && stack.height == master.height, "master and stack dimensions differ");
        anyhow::ensure!(
            horizon.is_finite() && (0.0..=1.0).contains(&horizon),
            "horizon must be 0..1"
        );
        anyhow::ensure!(feather.is_finite() && feather >= 0.0, "feather must be >= 0");
        let width = stack.width;
        let height = stack.height;
        let pixel_count = (width as usize)
            .checked_mul(height as usize)
            .context("image dimensions overflow")?;
        let frame_bytes = pixel_count
            .checked_mul(4)
            .and_then(|v| v.checked_mul(4))
            .context("frame size overflow")?;

        let stack_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("master-stack"),
            size: frame_bytes as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let master_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("master-frame"),
            size: frame_bytes as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let output_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("master-output"),
            size: frame_bytes as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let staging_buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("master-staging"),
            size: frame_bytes as u64,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.queue.write_buffer(&stack_buf, 0, bytemuck::cast_slice(&stack.pixels));
        self.queue.write_buffer(&master_buf, 0, bytemuck::cast_slice(&master.pixels));

        let params_buf = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("master-params"),
                contents: bytemuck::cast_slice(&[MasterParams {
                    width,
                    height,
                    horizon,
                    feather,
                }]),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("master-bind-group"),
            layout: &self.master_bind_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: stack_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: master_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: output_buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: params_buf.as_entire_binding(),
                },
            ],
        });

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("master-encoder"),
            });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("master-pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.master_pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.dispatch_workgroups(pixel_count.div_ceil(256) as u32, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&output_buf, 0, &staging_buf, 0, frame_bytes as u64);
        self.queue.submit(Some(encoder.finish()));

        let slice = staging_buf.slice(..(frame_bytes as u64));
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
        self.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        })?;
        rx.recv().context("master readback channel closed")??;
        let data = slice
            .get_mapped_range()
            .context("failed to map master output")?;
        let mut output = vec![0.0f32; pixel_count * 4];
        output.copy_from_slice(bytemuck::cast_slice::<u8, f32>(&data));
        drop(data);
        staging_buf.unmap();

        Frame::new(width, height, output)
    }
}

fn develop_tile_capacity(
    limits: &wgpu::Limits,
    pixel_count: usize,
    max_tile_pixels: Option<usize>,
) -> Result<usize> {
    let max_buffer_bytes =
        usize::try_from(limits.max_buffer_size).context("GPU buffer limit is too large")?;
    let max_storage_bytes = (limits.max_storage_buffer_binding_size as usize).min(max_buffer_bytes);
    let pixel_bytes = std::mem::size_of::<[f32; 4]>();
    let storage_capacity = max_storage_bytes / pixel_bytes;
    let dispatch_capacity = (limits.max_compute_workgroups_per_dimension as usize)
        .checked_mul(256)
        .context("GPU dispatch limit overflow")?;
    let mut tile_capacity = pixel_count.min(storage_capacity).min(dispatch_capacity);
    if let Some(max_tile_pixels) = max_tile_pixels {
        anyhow::ensure!(max_tile_pixels > 0, "tile pixel limit must be positive");
        tile_capacity = tile_capacity.min(max_tile_pixels);
    }
    anyhow::ensure!(
        tile_capacity > 0,
        "GPU buffer limits cannot hold one pixel for develop"
    );
    Ok(tile_capacity)
}

fn create_develop_pipeline(
    device: &wgpu::Device,
) -> (wgpu::BindGroupLayout, wgpu::ComputePipeline) {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("develop-shader"),
        source: wgpu::ShaderSource::Wgsl(include_str!("shaders/develop.wgsl").into()),
    });
    let bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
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
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("develop-layout"),
        bind_group_layouts: &[Some(&bind_layout)],
        ..Default::default()
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("develop-pipeline"),
        layout: Some(&pipeline_layout),
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    (bind_layout, pipeline)
}

fn create_lp_pipeline(device: &wgpu::Device) -> (wgpu::BindGroupLayout, wgpu::ComputePipeline) {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("lp-shader"),
        source: wgpu::ShaderSource::Wgsl(include_str!("shaders/lp.wgsl").into()),
    });
    let storage_rw = || wgpu::BindingType::Buffer {
        ty: wgpu::BufferBindingType::Storage { read_only: false },
        has_dynamic_offset: false,
        min_binding_size: None,
    };
    let bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("lp-bind-layout"),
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
                ty: storage_rw(),
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: storage_rw(),
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: storage_rw(),
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 4,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 5,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: storage_rw(),
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 6,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("lp-layout"),
        bind_group_layouts: &[Some(&bind_layout)],
        ..Default::default()
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("lp-pipeline"),
        layout: Some(&pipeline_layout),
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    (bind_layout, pipeline)
}

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct FillParams {
    width: u32,
    height: u32,
    gap_size: u32,
    _pad: u32,
}

fn create_fill_pipeline(device: &wgpu::Device) -> (wgpu::BindGroupLayout, wgpu::ComputePipeline) {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("fill-shader"),
        source: wgpu::ShaderSource::Wgsl(include_str!("shaders/fillgaps.wgsl").into()),
    });
    let storage_rw = || wgpu::BindingType::Buffer {
        ty: wgpu::BufferBindingType::Storage { read_only: false },
        has_dynamic_offset: false,
        min_binding_size: None,
    };
    let bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("fill-bind-layout"),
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
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: storage_rw(),
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 3,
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
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("fill-layout"),
        bind_group_layouts: &[Some(&bind_layout)],
        ..Default::default()
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("fill-pipeline"),
        layout: Some(&pipeline_layout),
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    (bind_layout, pipeline)
}

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct StrayParams {
    width: u32,
    height: u32,
    factor: f32,
    _pad: f32,
}

fn create_stray_pipeline(device: &wgpu::Device) -> (wgpu::BindGroupLayout, wgpu::ComputePipeline) {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("stray-shader"),
        source: wgpu::ShaderSource::Wgsl(include_str!("shaders/stray_light.wgsl").into()),
    });
    let bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("stray-bind-layout"),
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
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("stray-layout"),
        bind_group_layouts: &[Some(&bind_layout)],
        ..Default::default()
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("stray-pipeline"),
        layout: Some(&pipeline_layout),
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    (bind_layout, pipeline)
}

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct TrailGlowParams {
    width: u32,
    height: u32,
    radius: u32,
    strength: f32,
}

/// Trail glow: two pipelines over one layout (bindings 0..3). `blur_h` uses
/// 0..2 (binding 3 is still provided in the bind group, unused); `blur_v_add`
/// uses all four.
fn create_glow_pipeline(
    device: &wgpu::Device,
) -> (wgpu::BindGroupLayout, wgpu::ComputePipeline, wgpu::ComputePipeline) {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("trail-glow-shader"),
        source: wgpu::ShaderSource::Wgsl(include_str!("shaders/trail_glow.wgsl").into()),
    });
    let bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("trail-glow-bind-layout"),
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
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: false },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("trail-glow-layout"),
        bind_group_layouts: &[Some(&bind_layout)],
        ..Default::default()
    });
    let pipeline_h = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("trail-glow-h"),
        layout: Some(&pipeline_layout),
        module: &shader,
        entry_point: Some("blur_h"),
        compilation_options: Default::default(),
        cache: None,
    });
    let pipeline_v = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("trail-glow-v"),
        layout: Some(&pipeline_layout),
        module: &shader,
        entry_point: Some("blur_v_add"),
        compilation_options: Default::default(),
        cache: None,
    });
    (bind_layout, pipeline_h, pipeline_v)
}

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct MasterParams {
    width: u32,
    height: u32,
    horizon: f32,
    feather: f32,
}

fn create_master_pipeline(
    device: &wgpu::Device,
) -> (wgpu::BindGroupLayout, wgpu::ComputePipeline) {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("master-shader"),
        source: wgpu::ShaderSource::Wgsl(include_str!("shaders/master.wgsl").into()),
    });
    let bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("master-bind-layout"),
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
                    ty: wgpu::BufferBindingType::Storage { read_only: true },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage { read_only: false },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 3,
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
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("master-layout"),
        bind_group_layouts: &[Some(&bind_layout)],
        ..Default::default()
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("master-pipeline"),
        layout: Some(&pipeline_layout),
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    (bind_layout, pipeline)
}

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    num_frames: u32,
    sigma: f32,
    mask_words_per_frame: u32,
    mode: u32,
    tile_pixels: u32,
    flying_enabled: u32,
    flying_sensitivity: f32,
    fading_enabled: u32,
    fading_method: u32,
    _padding: u32,
}

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct DevelopParams {
    width: u32,
    height: u32,
    black: f32,
    white: f32,
    gamma: f32,
    gain_r: f32,
    gain_g: f32,
    gain_b: f32,
    vignette: f32,
    img_width: u32,
    img_height: u32,
    start_pixel: u32,
}

#[repr(C)]
#[derive(Copy, Clone, bytemuck::Pod, bytemuck::Zeroable)]
struct LpParams {
    width: u32,
    height: u32,
    block_size: u32,
    grid_w: u32,
    grid_h: u32,
    reduction_k: f32,
    blur_radius: u32,
    stage: u32,
    band_row0: u32,
    band_rows: u32,
    uniformity: f32,
    uniform_lum: f32,
    gain_factor: f32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stacking::StackMode;

    #[test]
    fn gpu_develop_applies_wb_gains_and_levels() {
        let gpu = match GpuContext::new() {
            Ok(Some(gpu)) => gpu,
            Ok(None) => {
                eprintln!("Skipping GPU develop test: no adapter available");
                return;
            }
            Err(error) => {
                eprintln!("Skipping GPU develop test: {error:#}");
                return;
            }
        };
        // 3x1 frame: the final pixel also exercises a partial tile below.
        let pixels = vec![
            0.5, 0.5, 0.5, 0.25, 0.5, 0.5, 0.5, 0.25, 0.5, 0.5, 0.5, 0.25,
        ];
        let frame = Frame::new(3, 1, pixels).unwrap();
        let out = gpu.develop(&frame, 0.0, 1.0, 1.0, [2.0, 1.0, 1.0], 0.0).unwrap();
        // R is doubled by the gain, then clamped to 1.0; G/B unchanged; alpha intact.
        assert!((out.pixels[0] - 1.0).abs() < 1e-5, "{:?}", out.pixels);
        assert!((out.pixels[1] - 0.5).abs() < 1e-5, "{:?}", out.pixels);
        assert!((out.pixels[2] - 0.5).abs() < 1e-5, "{:?}", out.pixels);
        assert!((out.pixels[3] - 0.25).abs() < 1e-5, "{:?}", out.pixels);
        let tiled = gpu
            .develop_inner(&frame, 0.0, 1.0, 1.0, [2.0, 1.0, 1.0], 0.0, Some(2))
            .unwrap();
        assert_eq!(out.pixels, tiled.pixels);
    }

    #[test]
    fn gpu_develop_vignette_brightens_corners() {
        let gpu = match GpuContext::new() {
            Ok(Some(gpu)) => gpu,
            Ok(None) | Err(_) => return,
        };
        let [w, h] = [8usize, 8usize];
        let mut pixels = vec![0.0f32; w * h * 4];
        for i in (0..pixels.len()).step_by(4) {
            pixels[i] = 0.5;
            pixels[i + 1] = 0.5;
            pixels[i + 2] = 0.5;
            pixels[i + 3] = 1.0;
        }
        let frame = Frame::new(w as u32, h as u32, pixels).unwrap();
        let plain = gpu.develop(&frame, 0.0, 1.0, 1.0, [1.0, 1.0, 1.0], 0.0).unwrap();
        let vig = gpu.develop(&frame, 0.0, 1.0, 1.0, [1.0, 1.0, 1.0], 0.5).unwrap();
        let corner = (0 * 8 + 0) * 4;
        let center = (3 * 8 + 4) * 4;
        assert!(vig.pixels[corner] > plain.pixels[corner] + 1e-4);
        // center is barely affected (r2 small).
        assert!((vig.pixels[center] - plain.pixels[center]).abs() < 0.05);
    }

    #[test]
    fn gpu_trail_glow_spreads_bright_pixel() {
        let gpu = match GpuContext::new() {
            Ok(Some(gpu)) => gpu,
            Ok(None) | Err(_) => return,
        };
        let [w, h] = [8usize, 8usize];
        let mut pixels = vec![0.0f32; w * h * 4];
        for i in (0..pixels.len()).step_by(4) {
            pixels[i + 3] = 1.0;
        }
        let center = (4 * 8 + 4) * 4;
        pixels[center] = 1.0;
        pixels[center + 1] = 1.0;
        pixels[center + 2] = 1.0;
        let frame = Frame::new(w as u32, h as u32, pixels).unwrap();
        let out = gpu.trail_glow(&frame, 1.0, 2).unwrap();
        let neighbor = (4 * 8 + 5) * 4;
        assert!(out.pixels[neighbor] > 0.01, "{:?}", out.pixels);
        assert!(out.pixels[0] < 0.01);
        assert!((out.pixels[3] - 1.0).abs() < 1e-5);
    }

    #[test]
    fn gpu_master_fusion_replaces_ground_below_horizon() {
        let gpu = match GpuContext::new() {
            Ok(Some(gpu)) => gpu,
            Ok(None) | Err(_) => return,
        };
        let [w, h] = [8usize, 8usize];
        let mut stack_px = vec![0.1f32; w * h * 4];
        let mut master_px = vec![0.9f32; w * h * 4];
        for i in (0..stack_px.len()).step_by(4) {
            stack_px[i + 3] = 1.0;
            master_px[i + 3] = 1.0;
        }
        let stack = Frame::new(w as u32, h as u32, stack_px).unwrap();
        let master = Frame::new(w as u32, h as u32, master_px).unwrap();
        let out = gpu.composite_master(&stack, &master, 0.5, 0.0).unwrap();
        // Bottom row (y=7) is ground -> master value.
        let bottom = (7 * 8 + 4) * 4;
        assert!(out.pixels[bottom] > 0.8, "{:?}", out.pixels);
        // Top row (y=0) is sky -> stack value.
        let top = (0 * 8 + 4) * 4;
        assert!(out.pixels[top] < 0.2);
        assert!((out.pixels[3] - 1.0).abs() < 1e-5);
    }

    #[test]
    fn gpu_fill_gaps_closes_rejected_gap() {
        let gpu = match GpuContext::new() {
            Ok(Some(gpu)) => gpu,
            Ok(None) => {
                eprintln!("Skipping GPU fill test: no adapter available");
                return;
            }
            Err(error) => {
                eprintln!("Skipping GPU fill test: {error:#}");
                return;
            }
        };
        let mut pixels = vec![0.1f32; 16 * 16 * 4];
        for p in pixels.as_chunks_mut::<4>().0 {
            p[3] = 1.0;
        }
        // Bright neighbor at (1, 0).
        let nb = (0 * 16 + 1) as usize * 4;
        pixels[nb..nb + 4].copy_from_slice(&[0.9, 0.9, 0.9, 1.0]);
        let frame = Frame::new(16, 16, pixels).unwrap();
        let mut mask = vec![0u32; 16 * 16];
        mask[0] = 255; // rejected pixel at (0, 0)
        let out = gpu.fill_gaps(&frame, &mask, 4).unwrap();
        assert!(
            (out.pixels[0] - 0.9).abs() < 1e-5,
            "gap not filled: {:?}",
            out.pixels[0]
        );
        // Bright neighbor (1,0) unchanged; dark non-rejected pixel (2,0) unchanged.
        assert!((out.pixels[4] - 0.9).abs() < 1e-5);
        assert!((out.pixels[8] - 0.1).abs() < 1e-5);
    }

    #[test]
    fn gpu_trail_fading_dims_early_frame() {
        let gpu = match GpuContext::new() {
            Ok(Some(gpu)) => gpu,
            Ok(None) => {
                eprintln!("Skipping GPU fading test: no adapter available");
                return;
            }
            Err(error) => {
                eprintln!("Skipping GPU fading test: {error:#}");
                return;
            }
        };
        // 6 frames; pixel 0 bright (0.9) only in frame 0, dark elsewhere.
        let frames = (0..6)
            .map(|index| {
                let mut pixels = vec![0.1; 32 * 32 * 4];
                for pixel in pixels.as_chunks_mut::<4>().0 {
                    pixel[3] = 1.0;
                }
                if index == 0 {
                    pixels[..4].copy_from_slice(&[0.9, 0.9, 0.9, 1.0]);
                }
                Frame::new(32, 32, pixels).unwrap()
            })
            .collect::<Vec<_>>();

        let (nofade, _, _) = gpu
            .stack(
                &frames,
                2.5,
                StackMode::Trails,
                None,
                &FlyingSettings::default(),
                &TrailSettings::default(),
            )
            .unwrap();
        assert!(
            (nofade.pixels[0] - 0.9).abs() < 1e-5,
            "no-fade max: {:?}",
            nofade.pixels[0]
        );

        let (fade, _, _) = gpu
            .stack(
                &frames,
                2.5,
                StackMode::Trails,
                None,
                &FlyingSettings::default(),
                &TrailSettings {
                    fading: true,
                    fading_method: 0,
                },
            )
            .unwrap();
        // Linear fade: frame 0 weight 0 -> pixel 0 falls back to the dark frames.
        assert!(
            (fade.pixels[0] - 0.1).abs() < 1e-5,
            "faded pixel: {:?}",
            fade.pixels[0]
        );
    }

    #[test]
    fn gpu_stray_light_suppresses_isolated_bright() {
        let gpu = match GpuContext::new() {
            Ok(Some(gpu)) => gpu,
            Ok(None) => {
                eprintln!("Skipping GPU stray test: no adapter available");
                return;
            }
            Err(error) => {
                eprintln!("Skipping GPU stray test: {error:#}");
                return;
            }
        };
        // Background 0.2 with one isolated bright stray pixel at (8, 8).
        let mut pixels = vec![0.2; 32 * 32 * 4];
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel[3] = 1.0;
        }
        let stray = (8 * 32 + 8) as usize * 4;
        pixels[stray..stray + 4].copy_from_slice(&[0.9, 0.9, 0.9, 1.0]);
        let frame = Frame::new(32, 32, pixels).unwrap();
        let out = gpu.suppress_stray_light(&frame, 2.0).unwrap();
        assert!(
            out.pixels[stray] < 0.5,
            "stray not suppressed: {:?}",
            out.pixels[stray]
        );
        assert!((out.pixels[0] - 0.2).abs() < 1e-5, "background changed");
    }

    #[test]
    fn develop_tile_capacity_respects_storage_dispatch_and_test_limits() {
        let limits = wgpu::Limits {
            max_storage_buffer_binding_size: 64,
            max_buffer_size: 64,
            max_compute_workgroups_per_dimension: 1,
            ..Default::default()
        };
        assert_eq!(develop_tile_capacity(&limits, 10_000, None).unwrap(), 4);
        assert_eq!(develop_tile_capacity(&limits, 10_000, Some(2)).unwrap(), 2);
        assert!(develop_tile_capacity(&limits, 1, Some(0)).is_err());
    }

    #[test]
    fn gpu_stack_clips_transients_and_composes_trails() {
        let gpu = match GpuContext::new() {
            Ok(Some(gpu)) => gpu,
            Ok(None) => {
                eprintln!("Skipping GPU stack test: no adapter available");
                return;
            }
            Err(error) => {
                eprintln!("Skipping GPU stack test: {error:#}");
                return;
            }
        };
        let stars = [
            (4, 4),
            (10, 8),
            (20, 6),
            (8, 20),
            (18, 18),
            (27, 25),
            (24, 13),
        ];
        let frames = (0..6)
            .map(|index| {
                let mut pixels = vec![0.1; 32 * 32 * 4];
                for pixel in pixels.as_chunks_mut::<4>().0 {
                    pixel[3] = 1.0;
                }
                for &(x, y) in &stars {
                    let pixel = (y * 32 + x) as usize * 4;
                    pixels[pixel..pixel + 4].copy_from_slice(&[0.8, 0.8, 0.8, 1.0]);
                }
                if index == 0 {
                    pixels[..4].copy_from_slice(&[0.9, 0.9, 0.9, 1.0]);
                }
                Frame::new(32, 32, pixels).unwrap()
            })
            .collect::<Vec<_>>();

        let (sky, _, _) = gpu
            .stack(
                &frames,
                2.5,
                StackMode::Sky,
                None,
                &FlyingSettings::default(),
                &TrailSettings::default(),
            )
            .unwrap();
        assert!((sky.pixels[0] - 0.1).abs() < 1e-5);

        let (tiled_sky, _, _) = gpu
            .stack_inner(
                &frames,
                2.5,
                StackMode::Sky,
                None,
                &FlyingSettings::default(),
                &TrailSettings::default(),
                Some(384),
            )
            .unwrap();
        assert!(
            sky.pixels
                .iter()
                .zip(tiled_sky.pixels.iter())
                .all(|(whole, tiled)| (whole - tiled).abs() < 1e-5)
        );

        let (trails, _, _) = gpu
            .stack(
                &frames,
                2.5,
                StackMode::Trails,
                None,
                &FlyingSettings::default(),
                &TrailSettings::default(),
            )
            .unwrap();
        assert!((trails.pixels[0] - 0.9).abs() < 1e-5);
    }

    #[test]
    fn gpu_flying_rejection_removes_transient_pixel() {
        let gpu = match GpuContext::new() {
            Ok(Some(gpu)) => gpu,
            Ok(None) => {
                eprintln!("Skipping GPU flying test: no adapter available");
                return;
            }
            Err(error) => {
                eprintln!("Skipping GPU flying test: {error:#}");
                return;
            }
        };
        // 4 frames (< 6) so sigma-clipping is disabled; stars let alignment
        // succeed; a transient at (0,0) in frame 0 only. Flying rejection must
        // clean it; without it the transient contaminates the mean.
        let stars = [(4, 4), (10, 8), (20, 6), (8, 20)];
        let frames = (0..4)
            .map(|index| {
                let mut pixels = vec![0.1; 32 * 32 * 4];
                for pixel in pixels.as_chunks_mut::<4>().0 {
                    pixel[3] = 1.0;
                }
                for &(x, y) in &stars {
                    let pixel = (y * 32 + x) as usize * 4;
                    pixels[pixel..pixel + 4].copy_from_slice(&[0.8, 0.8, 0.8, 1.0]);
                }
                if index == 0 {
                    pixels[..4].copy_from_slice(&[0.9, 0.9, 0.9, 1.0]);
                }
                Frame::new(32, 32, pixels).unwrap()
            })
            .collect::<Vec<_>>();

        let (clean, _, flying) = gpu
            .stack(
                &frames,
                2.5,
                StackMode::Sky,
                None,
                &FlyingSettings {
                    enabled: true,
                    sensitivity: 1.0,
                },
                &TrailSettings::default(),
            )
            .unwrap();
        assert!(
            clean.pixels[0] < 0.2,
            "transient not rejected: {:?}",
            clean.pixels[0]
        );
        assert!(
            flying.counts.total >= 1,
            "flying counter should count the transient"
        );
        assert_eq!(
            flying.mask.get(0),
            Some(&255u32),
            "rejected pixel must be masked"
        );

        let (dirty, _, _) = gpu
            .stack(
                &frames,
                2.5,
                StackMode::Sky,
                None,
                &FlyingSettings::default(),
                &TrailSettings::default(),
            )
            .unwrap();
        assert!(
            dirty.pixels[0] > 0.2,
            "transient should survive without rejection"
        );
    }

    #[test]
    fn gpu_light_pollution_subtracts_background() {
        let gpu = match GpuContext::new() {
            Ok(Some(gpu)) => gpu,
            Ok(None) => {
                eprintln!("Skipping GPU light-pollution test: no adapter available");
                return;
            }
            Err(error) => {
                eprintln!("Skipping GPU light-pollution test: {error:#}");
                return;
            }
        };
        // Uniform background 0.2 with full sky coverage; reduction 5 removes it fully.
        let mut pixels = vec![0.2; 32 * 32 * 4];
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel[3] = 1.0;
        }
        let frame = Frame::new(32, 32, pixels).unwrap();
        let full_mask = vec![255u8; 32 * 32];
        let out = gpu
            .reduce_light_pollution(
                &frame,
                &LpSettings {
                    reduction: 5.0,
                    ..Default::default()
                },
                Some(&full_mask),
            )
            .unwrap();
        assert!(
            out.pixels[0] < 0.05,
            "background not removed: {:?}",
            out.pixels[0]
        );
        assert!((out.pixels[3] - 1.0).abs() < 1e-5, "alpha must stay intact");
        // reduction 0 is a no-op clone.
        let zero = gpu
            .reduce_light_pollution(
                &frame,
                &LpSettings {
                    reduction: 0.0,
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        assert_eq!(zero.pixels, frame.pixels);
    }

    /// Runs the real pipeline (load -> sky detection -> LP) on a user photo when
    /// NEBULA_LP_PHOTO is set, verifying the photo is not erased by LP.
    #[test]
    fn lp_real_photo_not_erased() {
        let path = match std::env::var("NEBULA_LP_PHOTO") {
            Ok(p) => std::path::PathBuf::from(p),
            Err(_) => {
                eprintln!("skip lp_real_photo_not_erased: NEBULA_LP_PHOTO not set");
                return;
            }
        };
        let gpu = match GpuContext::new() {
            Ok(Some(gpu)) => gpu,
            Ok(None) => {
                eprintln!("skip lp_real_photo_not_erased: no gpu adapter");
                return;
            }
            Err(error) => {
                eprintln!("skip lp_real_photo_not_erased: gpu error {error:#}");
                return;
            }
        };
        let frame = match crate::image::load_frame(&path) {
            Ok(f) => f,
            Err(error) => {
                eprintln!("load failed: {error:#}");
                return;
            }
        };
        let preview = match crate::image::frame_to_linear_preview(&frame, 1024) {
            Ok(p) => p,
            Err(error) => {
                eprintln!("preview failed: {error:#}");
                return;
            }
        };
        let mask = match crate::masks::detect_sky_mask(&preview, preview.width, preview.height) {
            Ok(m) => m,
            Err(error) => {
                eprintln!("sky detection failed: {error:#}");
                return;
            }
        };
        let sky_frac = mask.iter().filter(|&&v| v > 128).count() as f32 / mask.len() as f32;
        let mean_lum = |f: &Frame| -> f32 {
            f.pixels
                .iter()
                .step_by(4)
                .map(|r| *r)
                .sum::<f32>()
                / (f.pixels.len() / 4).max(1) as f32
        };
        let before = mean_lum(&preview);
        let settings = LpSettings {
            reduction: 2.0,
            ..Default::default()
        };
        let out = gpu
            .reduce_light_pollution(&preview, &settings, Some(&mask))
            .expect("lp apply");
        let after = mean_lum(&out);
        eprintln!(
            "sky coverage {:.2}, mean lum before {:.4} after {:.4}",
            sky_frac, before, after
        );
        assert!(
            after > 0.001,
            "photo erased by LP: mean lum {after}"
        );
    }
}
