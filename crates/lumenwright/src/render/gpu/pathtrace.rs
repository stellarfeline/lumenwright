//! HQ mode on the GPU: the WGSL port of the path-tracing kernel as a compute shader.

use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use bytemuck::{Pod, Zeroable};
use lumenwright_kernel::Params;

use super::GpuBackend;
use crate::render::HqFrame;

/// Target wall time per submission; long dispatches can trip OS GPU watchdogs.
const TARGET_DISPATCH: Duration = Duration::from_millis(150);
const WORKGROUP_SIZE: u32 = 8;
const ACCUMULATOR_BYTES: u64 = std::mem::size_of::<[f32; 4]>() as u64;

// Keep the dispatch bounds out of the shared CPU/CUDA frame parameters.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct DispatchParams {
    kernel: Params,
    rows: [u32; 4],
}

fn band_height(width: u32, height: u32, limits: &wgpu::Limits) -> Result<u32> {
    let max_groups = limits.max_compute_workgroups_per_dimension;
    ensure!(
        width.div_ceil(WORKGROUP_SIZE) <= max_groups,
        "image width {width} exceeds this GPU's compute dispatch limit"
    );
    let bytes_per_row = u64::from(width) * ACCUMULATOR_BYTES;
    let buffer_limit = limits
        .max_buffer_size
        .min(limits.max_storage_buffer_binding_size);
    let max_rows = (buffer_limit / bytes_per_row)
        .min(u64::from(max_groups) * u64::from(WORKGROUP_SIZE))
        .min(u64::from(height)) as u32;
    ensure!(
        max_rows > 0,
        "one image row exceeds this GPU's accumulation buffer limit"
    );
    // Balance the bands so a frame just over the limit does not allocate an almost-full buffer.
    Ok(height.div_ceil(height.div_ceil(max_rows)))
}

pub fn render(
    gpu: &GpuBackend,
    f: &HqFrame,
    progress: &(dyn Fn(u32, u32) + Sync),
) -> Result<Vec<[f32; 3]>> {
    let device = &gpu.device;
    let s = f.scene;
    let (w, h) = (f.params.frame[0], f.params.frame[1]);
    let spp = f.spp.max(1);
    let rows_per_band = band_height(w, h, &device.limits())?;
    let row_bytes = u64::from(w) * ACCUMULATOR_BYTES;
    let mut hdr = Vec::new();
    hdr.try_reserve_exact(usize::try_from(u64::from(w) * u64::from(h))?)
        .with_context(|| format!("allocating radiance for {w}x{h}"))?;

    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("pathtrace.wgsl"),
        source: wgpu::ShaderSource::Wgsl(include_str!("pathtrace.wgsl").into()),
    });
    let ubuf = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("params"),
        size: std::mem::size_of::<DispatchParams>() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let grid = gpu.storage_buffer("grid", bytemuck::cast_slice(&s.grid))?;
    let models = gpu.storage_buffer("models", bytemuck::cast_slice(&s.models))?;
    let quads = gpu.storage_buffer("quads", bytemuck::cast_slice(&s.quads))?;
    let atlas = gpu.storage_buffer("atlas", bytemuck::cast_slice(&s.atlas))?;
    let emitters = gpu.storage_buffer("emitters", bytemuck::cast_slice(&s.emitters))?;
    let emitter_grid = gpu.storage_buffer("emitter grid", bytemuck::cast_slice(&s.emitter_grid))?;
    let sky = gpu.storage_buffer("sky cache", bytemuck::cast_slice(&f.sky))?;
    let accum = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("accum"),
        size: row_bytes * u64::from(rows_per_band),
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::COPY_SRC
            | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });

    let storage = |binding: u32, read_only: bool| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::COMPUTE,
        ty: wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    };
    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("pt bgl"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            storage(1, true),
            storage(2, true),
            storage(3, true),
            storage(4, true),
            storage(5, false),
            storage(6, true),
            storage(7, true),
            storage(8, true),
        ],
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("pt bg"),
        layout: &bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: ubuf.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: grid.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: models.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: quads.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: atlas.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: accum.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: emitters.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: emitter_grid.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 8,
                resource: sky.as_entire_binding(),
            },
        ],
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("pt layout"),
        bind_group_layouts: &[Some(&bgl)],
        immediate_size: 0,
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("pathtrace"),
        layout: Some(&layout),
        module: &module,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });

    let mut batch = 1u32;
    let mut reported = 0u32;
    let t0 = Instant::now();
    for first_row in (0..h).step_by(rows_per_band as usize) {
        let rows = rows_per_band.min(h - first_row);
        let bytes = row_bytes * u64::from(rows);
        let mut params = DispatchParams {
            kernel: f.params,
            rows: [first_row, rows, 0, 0],
        };
        let mut done = 0u32;
        // Progressive accumulation within a band, with adaptive submission sizes.
        while done < spp {
            let n = batch.min(spp - done);
            params.kernel.frame[2] = done;
            params.kernel.misc_u[1] = n;
            gpu.queue
                .write_buffer(&ubuf, 0, bytemuck::bytes_of(&params));
            let mut enc = device.create_command_encoder(&Default::default());
            if done == 0 {
                enc.clear_buffer(&accum, 0, Some(bytes));
            }
            {
                let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                    label: Some("pt"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(&pipeline);
                pass.set_bind_group(0, &bind_group, &[]);
                pass.dispatch_workgroups(
                    w.div_ceil(WORKGROUP_SIZE),
                    rows.div_ceil(WORKGROUP_SIZE),
                    1,
                );
            }
            let start = Instant::now();
            gpu.queue.submit([enc.finish()]);
            device
                .poll(wgpu::PollType::wait_indefinitely())
                .map_err(|e| anyhow::anyhow!("GPU poll failed: {e}"))?;
            let took = start.elapsed();
            done += n;
            let row_samples =
                u64::from(first_row) * u64::from(spp) + u64::from(rows) * u64::from(done);
            let complete = (row_samples / u64::from(h)) as u32;
            if complete > reported {
                progress(complete, spp);
                reported = complete;
            }
            if took < TARGET_DISPATCH / 2 {
                batch = (batch * 2).min(64);
            } else if took > TARGET_DISPATCH * 2 && batch > 1 {
                batch /= 2;
            }
        }
        let data = gpu.read_buffer(&accum, bytes)?;
        let band: &[[f32; 4]] = bytemuck::cast_slice(&data);
        hdr.extend(band.iter().map(|a| {
            let n = a[3].max(1.0);
            [a[0] / n, a[1] / n, a[2] / n]
        }));
    }
    log::info!(
        "gpu path tracing: {spp} spp at {w}x{h} in {:.2?}",
        t0.elapsed()
    );

    Ok(hdr)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_an_image_larger_than_a_gpu_buffer() {
        let limits = wgpu::Limits {
            max_buffer_size: u64::from(u32::MAX),
            max_storage_buffer_binding_size: u64::from(u32::MAX) - 3,
            ..Default::default()
        };
        let width = 16_384;
        let height = width;
        let rows = band_height(width, height, &limits).unwrap();
        assert!(rows < height);
        assert!(u64::from(rows) * u64::from(width) * ACCUMULATOR_BYTES <= limits.max_buffer_size);
        assert_eq!(band_height(640, 480, &limits).unwrap(), 480);
    }
}
