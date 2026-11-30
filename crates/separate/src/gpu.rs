// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! The network on a graphics card, as compute shaders (`gpu.wgsl`) through wgpu: Vulkan,
//! Metal or Direct3D 12. It does what [`model`](crate::model) does on the CPU, in the
//! same layout: channels last, `[band][frame][channel]` and `[step][channel]`.
//!
//! All of it is worked out once, when it is made: the shapes never change, so a run is a
//! fixed list of dispatches. Buffers are shared between steps that don't overlap. Each
//! layer is submitted on its own, so that a card that also draws the screen gets to.
//!
//! Drivers are not to be trusted blindly: see [`crate::Separator`], which compares a
//! card's results with the CPU's before using them.

use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::Duration;

use rayon::prelude::*;
use wgpu::util::DeviceExt as _;

use crate::buffer::Buffer;
use crate::layers::{HEADS, Kernel, UP, UP_PADDING};
use crate::model::{
    BOTTOM_BANDS, DEPTH, EMBEDDING_GAIN, LAYERS, TOKEN, WIDTHS, band_positions, time_positions,
    time_tokens, time_width,
};
use crate::signal::{BANDS, FRAMES, PARTS};
use crate::weights::Weights;
use crate::{Error, SEGMENT, STEMS};

/// Invocations per workgroup, as in the shaders.
const WORKGROUP: usize = 64;
/// A card that takes longer than this over one layer has hung.
const TIMEOUT: Duration = Duration::from_secs(20);

/// A graphics card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Card {
    pub name: String,
    pub driver: String,
    pub integrated: bool,
}

/// The cards there are that could do it, the likeliest fastest first.
pub fn cards() -> Vec<Card> {
    adapters().into_iter().map(|(card, _)| card).collect()
}

fn adapters() -> Vec<(Card, wgpu::Adapter)> {
    let instance = wgpu::Instance::default();
    let backends = wgpu::Backends::VULKAN | wgpu::Backends::METAL | wgpu::Backends::DX12;
    let mut found: Vec<(Card, wgpu::Adapter)> = Vec::new();
    for adapter in pollster::block_on(instance.enumerate_adapters(backends)) {
        let info = adapter.get_info();
        let integrated = match info.device_type {
            wgpu::DeviceType::DiscreteGpu => false,
            wgpu::DeviceType::IntegratedGpu => true,
            // Software, or who knows.
            _ => continue,
        };
        let card = Card {
            name: info.name,
            driver: format!("{:?} {} {}", info.backend, info.driver, info.driver_info),
            integrated,
        };
        // On Windows a card shows up once for each backend.
        if !found.iter().any(|(other, _)| other.name == card.name) {
            found.push((card, adapter));
        }
    }
    found.sort_by_key(|(card, _)| card.integrated);
    found
}

pub struct Network {
    device: wgpu::Device,
    queue: wgpu::Queue,
    stages: Vec<Vec<Step>>,
    bands_in: Arc<wgpu::Buffer>,
    time_in: Arc<wgpu::Buffer>,
    bands_out: Arc<wgpu::Buffer>,
    time_out: Arc<wgpu::Buffer>,
    bands_read: wgpu::Buffer,
    time_read: wgpu::Buffer,
    /// What went wrong, if anything did.
    problem: Arc<Mutex<Option<String>>>,
}

struct Step {
    pipeline: Arc<wgpu::ComputePipeline>,
    bind_group: wgpu::BindGroup,
    workgroups: u32,
}

const BANDS_OUT: usize = BANDS * FRAMES * PARTS * STEMS;
const TIME_OUT: usize = SEGMENT * 2 * STEMS;

impl Network {
    pub fn new(card: &Card, weights: &Weights, key_stride: usize) -> Result<Self, Error> {
        let (_, adapter) = adapters()
            .into_iter()
            .find(|(c, _)| c == card)
            .ok_or_else(|| Error::Gpu("the card is gone".into()))?;
        let descriptor = wgpu::DeviceDescriptor {
            label: Some("stems"),
            required_limits: wgpu::Limits::default(),
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            ..Default::default()
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&descriptor))
            .map_err(|e| Error::Gpu(e.to_string()))?;
        let problem = Arc::new(Mutex::new(None));
        let note = |problem: &Arc<Mutex<Option<String>>>, message: String| {
            problem
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get_or_insert(message);
        };
        let uncaptured = Arc::clone(&problem);
        device.on_uncaptured_error(Arc::new(move |err| note(&uncaptured, err.to_string())));
        let lost = Arc::clone(&problem);
        device.set_device_lost_callback(move |_, message| note(&lost, message));

        let mut plan = Plan::new(&device, &queue, weights, key_stride);
        let (bands_in, time_in, bands_out, time_out) = plan.network()?;
        let stages = std::mem::take(&mut plan.stages);
        let read = |size: usize| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("read"),
                size: (size * 4) as u64,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        };
        let network = Self {
            bands_read: read(BANDS_OUT),
            time_read: read(TIME_OUT),
            bands_in: bands_in.buffer,
            time_in: time_in.buffer,
            bands_out: bands_out.buffer,
            time_out: time_out.buffer,
            stages,
            device,
            queue,
            problem,
        };
        network.check()?;
        Ok(network)
    }

    fn check(&self) -> Result<(), Error> {
        let problem = self.problem.lock().unwrap_or_else(PoisonError::into_inner);
        match &*problem {
            Some(message) => Err(Error::Gpu(message.clone())),
            None => Ok(()),
        }
    }

    fn wait(&self, submission: wgpu::SubmissionIndex) -> Result<(), Error> {
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(TIMEOUT),
            })
            .map_err(|e| Error::Gpu(e.to_string()))?;
        self.check()
    }

    /// As [`crate::model::Network::run`], but the bands come out `[frame][band]`.
    pub fn run(
        &self,
        bands: &[f32],
        time: &[f32],
        go_on: &mut dyn FnMut() -> bool,
    ) -> Result<(Buffer, Buffer), Error> {
        // Two channels, padded to four.
        let mut padded = Buffer::zeros(SEGMENT * 4);
        for (to, from) in padded.chunks_exact_mut(4).zip(time.chunks_exact(2)) {
            to[..2].copy_from_slice(from);
        }
        self.queue
            .write_buffer(&self.bands_in, 0, bytemuck::cast_slice(bands));
        self.queue
            .write_buffer(&self.time_in, 0, bytemuck::cast_slice(&padded));
        let mut last = None;
        for (i, stage) in self.stages.iter().enumerate() {
            if !go_on() {
                return Err(Error::Stopped);
            }
            let mut encoder = self.device.create_command_encoder(&Default::default());
            {
                let mut pass = encoder.begin_compute_pass(&Default::default());
                for step in stage {
                    pass.set_pipeline(&step.pipeline);
                    pass.set_bind_group(0, &step.bind_group, &[]);
                    pass.dispatch_workgroups(step.workgroups, 1, 1);
                }
            }
            if i + 1 == self.stages.len() {
                let copies = [
                    (&self.bands_out, &self.bands_read, BANDS_OUT),
                    (&self.time_out, &self.time_read, TIME_OUT),
                ];
                for (from, to, count) in copies {
                    encoder.copy_buffer_to_buffer(from, 0, to, 0, (count * 4) as u64);
                }
            }
            let submission = self.queue.submit([encoder.finish()]);
            // One layer queued while one runs: enough to keep the card busy.
            if let Some(before) = last.replace(submission) {
                self.wait(before)?;
            }
        }
        let bands = self.read(&self.bands_read, BANDS_OUT)?;
        let time = self.read(&self.time_read, TIME_OUT)?;
        Ok((bands, time))
    }

    fn read(&self, buffer: &wgpu::Buffer, count: usize) -> Result<Buffer, Error> {
        let (send, receive) = mpsc::channel();
        buffer.map_async(wgpu::MapMode::Read, .., move |result| {
            let _ = send.send(result);
        });
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(TIMEOUT),
            })
            .map_err(|e| Error::Gpu(e.to_string()))?;
        self.check()?;
        match receive.try_recv() {
            Ok(Ok(())) => {}
            Ok(Err(err)) => return Err(Error::Gpu(err.to_string())),
            Err(_) => return Err(Error::Gpu("the results didn't come".into())),
        }
        let out = {
            let view = buffer
                .get_mapped_range(..)
                .map_err(|e| Error::Gpu(e.to_string()))?;
            let view: &[f32] = &bytemuck::cast_slice(&view)[..count];
            let mut out = Buffer::zeros(count);
            out.par_chunks_mut(1 << 16)
                .zip(view.par_chunks(1 << 16))
                .for_each(|(out, view)| out.copy_from_slice(view));
            out
        };
        buffer.unmap();
        match out.par_iter().all(|v| v.is_finite()) {
            true => Ok(out),
            false => Err(Error::Gpu("the results aren't numbers".into())),
        }
    }
}

/// As `Params` in the shaders.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, bytemuck::Pod, bytemuck::Zeroable)]
struct Params {
    seq_in: u32,
    seq_out: u32,
    batch: u32,
    steps: u32,
    stride: u32,
    dilation: u32,
    padding: u32,
    across: u32,
    groups_in: u32,
    groups_out: u32,
    in_seq: u32,
    in_batch: u32,
    out_seq: u32,
    out_batch: u32,
    in_row: u32,
    in_first: u32,
    out_row: u32,
    out_first: u32,
    weight_out: u32,
    weight_in: u32,
    weight_first: u32,
    gelu: u32,
    count: u32,
    scale: f32,
    tile: u32,
    unused: [u32; 3],
}

#[derive(Clone)]
struct Tensor {
    buffer: Arc<wgpu::Buffer>,
}

/// A convolution's weights on the card.
struct GpuKernel {
    weight: Tensor,
    bias: Tensor,
    groups_in: usize,
    groups_out: usize,
    steps: usize,
    /// Channels out, not counting padding.
    output: usize,
}

struct GpuNorm {
    weight: Tensor,
    bias: Tensor,
    channels: usize,
}

/// Rows of a tensor seen as sequences: sequence `b`, step `s` is row `s · seq + b · batch`.
#[derive(Clone, Copy)]
struct Rows {
    seq: usize,
    batch: usize,
}

struct Plan<'a> {
    device: &'a wgpu::Device,
    queue: &'a wgpu::Queue,
    weights: &'a Weights,
    key_stride: usize,
    shaders: wgpu::ShaderModule,
    pipelines: std::collections::HashMap<&'static str, Arc<wgpu::ComputePipeline>>,
    /// Every buffer made, to use again once nothing else holds it.
    pool: Vec<Tensor>,
    stage: Vec<Step>,
    stages: Vec<Vec<Step>>,
}

impl<'a> Plan<'a> {
    fn new(
        device: &'a wgpu::Device,
        queue: &'a wgpu::Queue,
        weights: &'a Weights,
        key_stride: usize,
    ) -> Self {
        Self {
            device,
            queue,
            weights,
            key_stride,
            // SAFETY: every index the shaders use is worked out from the parameters made
            // here, and stays inside the buffers bound with them.
            shaders: unsafe {
                device.create_shader_module_trusted(
                    wgpu::include_wgsl!("gpu.wgsl"),
                    wgpu::ShaderRuntimeChecks::unchecked(),
                )
            },
            pipelines: Default::default(),
            pool: Vec::new(),
            stage: Vec::new(),
            stages: Vec::new(),
        }
    }

    /// A buffer for `rows` rows of `groups` groups, with anything in it.
    fn tensor(&mut self, rows: usize, groups: usize) -> Tensor {
        let size = (rows * groups * 16) as u64;
        let free = self
            .pool
            .iter()
            .filter(|t| Arc::strong_count(&t.buffer) == 1)
            .filter(|t| (size..=size * 2).contains(&t.buffer.size()))
            .min_by_key(|t| t.buffer.size());
        if let Some(tensor) = free {
            return tensor.clone();
        }
        let tensor = Tensor {
            buffer: Arc::new(self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("tensor"),
                size,
                usage: wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_DST
                    | wgpu::BufferUsages::COPY_SRC,
                mapped_at_creation: false,
            })),
        };
        self.pool.push(tensor.clone());
        tensor
    }

    fn constant(&self, values: &[f32]) -> Tensor {
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("weights"),
            size: std::mem::size_of_val(values) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.queue
            .write_buffer(&buffer, 0, bytemuck::cast_slice(values));
        Tensor {
            buffer: Arc::new(buffer),
        }
    }

    /// Values per channel, padded with zeros to whole groups.
    fn per_channel(&self, values: &[f32]) -> Tensor {
        let mut values = values.to_vec();
        values.resize(values.len().next_multiple_of(4), 0.0);
        self.constant(&values)
    }

    fn named(&self, name: &str, channels: usize) -> Result<Tensor, Error> {
        Ok(self.per_channel(&self.weights.get(name, &[channels])?))
    }

    /// Weights by output group, then input: `[group][step][input]` of four outputs.
    fn kernel(&self, kernel: &Kernel) -> GpuKernel {
        let groups_in = kernel.input.div_ceil(4);
        let groups_out = kernel.output.div_ceil(4);
        let per_group = kernel.steps * groups_in * 4;
        let mut weight = vec![0.0; groups_out * per_group * 4];
        for o in 0..kernel.output {
            for s in 0..kernel.steps {
                for i in 0..kernel.input {
                    let at = (o / 4) * per_group + s * groups_in * 4 + i;
                    weight[at * 4 + o % 4] =
                        kernel.weight[(o * kernel.steps + s) * kernel.input + i];
                }
            }
        }
        GpuKernel {
            weight: self.constant(&weight),
            bias: self.per_channel(&kernel.bias),
            groups_in,
            groups_out,
            steps: kernel.steps,
            output: kernel.output,
        }
    }

    fn read(
        &self,
        name: &str,
        input: usize,
        output: usize,
        steps: usize,
    ) -> Result<GpuKernel, Error> {
        Ok(self.kernel(&Kernel::read(self.weights, name, input, output, steps)?))
    }

    fn read_transposed(&self, name: &str, input: usize, output: usize) -> Result<GpuKernel, Error> {
        let kernel = Kernel::read_transposed(self.weights, name, input, output, 8)?;
        Ok(self.kernel(&kernel))
    }

    fn norm(&self, name: &str, channels: usize) -> Result<GpuNorm, Error> {
        Ok(GpuNorm {
            weight: self.named(&format!("{name}.weight"), channels)?,
            bias: self.named(&format!("{name}.bias"), channels)?,
            channels,
        })
    }

    /// Add a step that does `groups` by `blocks` by `batch` outputs in tiles.
    fn tiled(
        &mut self,
        shader: &'static str,
        params: Params,
        buffers: &[(u32, &Tensor)],
        (groups, blocks, batch): (usize, usize, usize),
    ) {
        // Enough to be worth loading a tile of.
        let wide = match shader {
            "convolve" if groups >= 8 && params.groups_in >= 4 => Some("convolve_wide"),
            "scores" => Some("scores_wide"),
            _ => None,
        };
        if let Some(shader) = wide {
            let tiles = groups.div_ceil(8) * blocks.div_ceil(8) * batch;
            self.step(shader, params, buffers, tiles * WORKGROUP);
            return;
        }
        // The widest tile that fits exactly.
        let tile = [8, 4, 2]
            .into_iter()
            .find(|t| groups.is_multiple_of(*t))
            .unwrap_or(1);
        let tiles = groups.div_ceil(tile) * blocks.div_ceil(WORKGROUP / tile) * batch;
        let params = Params {
            tile: tile as u32,
            ..params
        };
        self.step(shader, params, buffers, tiles * WORKGROUP);
    }

    /// Add a step: `invocations` of a shader, with buffers at bindings.
    fn step(
        &mut self,
        shader: &'static str,
        params: Params,
        buffers: &[(u32, &Tensor)],
        invocations: usize,
    ) {
        let device = self.device;
        let shaders = &self.shaders;
        let pipeline = self.pipelines.entry(shader).or_insert_with(|| {
            Arc::new(
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(shader),
                    layout: None,
                    module: shaders,
                    entry_point: Some(shader),
                    compilation_options: Default::default(),
                    cache: None,
                }),
            )
        });
        let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(shader),
            contents: bytemuck::bytes_of(&params),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let mut entries = vec![wgpu::BindGroupEntry {
            binding: 0,
            resource: uniform.as_entire_binding(),
        }];
        entries.extend(buffers.iter().map(|(binding, t)| wgpu::BindGroupEntry {
            binding: *binding,
            resource: t.buffer.as_entire_binding(),
        }));
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(shader),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        self.stage.push(Step {
            pipeline: Arc::clone(pipeline),
            bind_group,
            workgroups: invocations.div_ceil(WORKGROUP) as u32,
        });
    }

    /// The steps so far are one submission.
    fn end_stage(&mut self) {
        if !self.stage.is_empty() {
            self.stages.push(std::mem::take(&mut self.stage));
        }
    }

    /// A convolution along sequences. `params` has what differs from a plain one.
    #[allow(clippy::too_many_arguments)]
    fn convolve(
        &mut self,
        x: &Tensor,
        kernel: &GpuKernel,
        batch: usize,
        (seq_in, rows_in): (usize, Rows),
        (seq_out, rows_out): (usize, Rows),
        params: Params,
    ) -> Tensor {
        let y = self.tensor(batch * seq_out, kernel.groups_out);
        let params = Params {
            seq_in: seq_in as u32,
            seq_out: seq_out as u32,
            batch: batch as u32,
            steps: kernel.steps as u32,
            groups_in: kernel.groups_in as u32,
            groups_out: kernel.groups_out as u32,
            in_seq: rows_in.seq as u32,
            in_batch: rows_in.batch as u32,
            out_seq: rows_out.seq as u32,
            out_batch: rows_out.batch as u32,
            in_row: kernel.groups_in as u32,
            out_row: kernel.groups_out as u32,
            weight_out: (kernel.steps * kernel.groups_in * 4) as u32,
            weight_in: 1,
            ..params
        };
        let size = (kernel.groups_out, seq_out.div_ceil(4), batch);
        let buffers = [(1, x), (2, &y), (3, &kernel.weight), (4, &kernel.bias)];
        self.tiled("convolve", params, &buffers, size);
        y
    }

    /// A convolution that keeps the length, along `batch` sequences of `length`.
    fn same(
        &mut self,
        x: &Tensor,
        kernel: &GpuKernel,
        batch: usize,
        length: usize,
        dilation: usize,
        gelu: bool,
    ) -> Tensor {
        let rows = Rows {
            seq: 1,
            batch: length,
        };
        let params = Params {
            stride: 1,
            dilation: dilation as u32,
            padding: (dilation * (kernel.steps / 2)) as u32,
            across: 1,
            gelu: gelu.into(),
            ..Params::default()
        };
        self.convolve(x, kernel, batch, (length, rows), (length, rows), params)
    }

    /// Kernel 8, stride 4, then GELU.
    fn down(
        &mut self,
        x: &Tensor,
        kernel: &GpuKernel,
        batch: usize,
        seq_in: usize,
        seq_out: usize,
        rows: Rows,
    ) -> Tensor {
        let params = Params {
            stride: UP as u32,
            dilation: 1,
            padding: UP_PADDING as u32,
            across: 1,
            gelu: 1,
            ..Params::default()
        };
        self.convolve(x, kernel, batch, (seq_in, rows), (seq_out, rows), params)
    }

    #[allow(clippy::too_many_arguments)]
    fn up(
        &mut self,
        x: &Tensor,
        kernel: &GpuKernel,
        batch: usize,
        seq_in: usize,
        seq_out: usize,
        (rows, rows_out): (Rows, Rows),
        gelu: bool,
    ) -> Tensor {
        let y = self.tensor(batch * seq_out, kernel.groups_out);
        let params = Params {
            seq_in: seq_in as u32,
            seq_out: seq_out as u32,
            batch: batch as u32,
            padding: UP_PADDING as u32,
            groups_in: kernel.groups_in as u32,
            groups_out: kernel.groups_out as u32,
            in_seq: rows.seq as u32,
            in_batch: rows.batch as u32,
            out_seq: rows_out.seq as u32,
            out_batch: rows_out.batch as u32,
            in_row: kernel.groups_in as u32,
            out_row: kernel.groups_out as u32,
            weight_out: (kernel.steps * kernel.groups_in * 4) as u32,
            gelu: gelu.into(),
            ..Params::default()
        };
        let blocks = (seq_out + UP_PADDING).div_ceil(4).div_ceil(4);
        let size = (kernel.groups_out, UP * blocks, batch);
        let buffers = [(1, x), (2, &y), (3, &kernel.weight), (4, &kernel.bias)];
        self.tiled("upsample", params, &buffers, size);
        y
    }

    /// Group normalisation of each of `batch` sequences, in place.
    fn normalise(&mut self, x: &Tensor, norm: &GpuNorm, batch: usize, length: usize, gelu: bool) {
        let groups = norm.channels.div_ceil(4);
        let per_sequence = length * groups;
        let mut runs = per_sequence.div_ceil(256);
        let mut stats = self.tensor((batch * runs).div_ceil(2), 1);
        let params = Params {
            seq_in: per_sequence as u32,
            batch: batch as u32,
            ..Params::default()
        };
        self.step("sums", params, &[(1, x), (5, &stats)], batch * runs);
        while runs > 1 {
            let params = Params {
                seq_in: runs as u32,
                batch: batch as u32,
                ..Params::default()
            };
            runs = runs.div_ceil(64);
            let total = self.tensor((batch * runs).div_ceil(2), 1);
            let buffers = [(5, &total), (6, &stats)];
            self.step("sums_again", params, &buffers, batch * runs);
            stats = total;
        }
        let params = Params {
            seq_in: per_sequence as u32,
            groups_out: groups as u32,
            count: (batch * per_sequence) as u32,
            scale: (length * norm.channels) as f32,
            gelu: gelu.into(),
            ..Params::default()
        };
        let buffers = [(2, x), (3, &norm.weight), (4, &norm.bias), (6, &stats)];
        self.step("normalise", params, &buffers, batch * per_sequence);
    }

    fn normalise_rows(&mut self, x: &Tensor, norm: &GpuNorm, rows: usize) -> Tensor {
        let groups = norm.channels.div_ceil(4);
        let y = self.tensor(rows, groups);
        let params = Params {
            seq_out: rows as u32,
            groups_out: groups as u32,
            ..Params::default()
        };
        let buffers = [(1, x), (2, &y), (3, &norm.weight), (4, &norm.bias)];
        self.step("normalise_rows", params, &buffers, rows);
        y
    }

    /// `y` is set to, or has added, the GLU of `x`.
    fn glu(&mut self, x: &Tensor, y: &Tensor, scale: &Tensor, rows: usize, half: usize, set: bool) {
        let groups = half.div_ceil(4);
        let params = Params {
            seq_out: rows as u32,
            groups_out: groups as u32,
            count: set.into(),
            ..Params::default()
        };
        let buffers = [(1, x), (2, y), (3, scale)];
        self.step("glu", params, &buffers, rows * groups);
    }

    fn glu_of(&mut self, x: &Tensor, rows: usize, channels: usize) -> Tensor {
        let half = channels / 2;
        let y = self.tensor(rows, half.div_ceil(4));
        let ones = self.constant(&vec![1.0; half]);
        self.glu(x, &y, &ones, rows, half, true);
        y
    }

    fn add(&mut self, y: &Tensor, x: &Tensor, count: usize) {
        let params = Params {
            count: count as u32,
            ..Params::default()
        };
        self.step("add", params, &[(1, x), (2, y)], count);
    }

    fn copy(&mut self, x: &Tensor, rows: usize, groups: usize) -> Tensor {
        let y = self.tensor(rows, groups);
        let params = Params {
            count: (rows * groups) as u32,
            ..Params::default()
        };
        self.step("copy", params, &[(1, x), (2, &y)], rows * groups);
        y
    }

    fn add_scaled(&mut self, y: &Tensor, x: &Tensor, scale: &Tensor, rows: usize, groups: usize) {
        let params = Params {
            count: (rows * groups) as u32,
            groups_out: groups as u32,
            ..Params::default()
        };
        let buffers = [(1, x), (2, y), (3, scale)];
        self.step("add_scaled", params, &buffers, rows * groups);
    }

    /// The residual branch, added to `x`.
    fn residual(
        &mut self,
        x: &Tensor,
        name: &str,
        channels: usize,
        batch: usize,
        length: usize,
    ) -> Result<(), Error> {
        let hidden = channels / 8;
        for d in 0..2 {
            let name = format!("{name}.dconv.layers.{d}");
            let narrow = self.read(&format!("{name}.0"), channels, hidden, 3)?;
            let norm = self.norm(&format!("{name}.1"), hidden)?;
            let widen = self.read(&format!("{name}.3"), hidden, 2 * channels, 1)?;
            let widen_norm = self.norm(&format!("{name}.4"), 2 * channels)?;
            let scale = self.named(&format!("{name}.6.scale"), channels)?;
            let y = self.same(x, &narrow, batch, length, 1 << d, false);
            self.normalise(&y, &norm, batch, length, true);
            let y = self.same(&y, &widen, batch, length, 1, false);
            self.normalise(&y, &widen_norm, batch, length, false);
            self.glu(&y, x, &scale, batch * length, channels, false);
        }
        Ok(())
    }

    fn time_encoder(
        &mut self,
        i: usize,
        x: &Tensor,
        length: usize,
    ) -> Result<(Tensor, usize), Error> {
        let name = format!("tencoder.{i}");
        let width = WIDTHS[i];
        let conv = self.read(&format!("{name}.conv"), time_width(i), width, 8)?;
        let rewrite = self.read(&format!("{name}.rewrite"), width, 2 * width, 1)?;
        let out = length.div_ceil(UP);
        let rows = Rows { seq: 1, batch: 0 };
        let y = self.down(x, &conv, 1, length, out, rows);
        self.residual(&y, &name, width, 1, out)?;
        let y = self.same(&y, &rewrite, 1, out, 1, false);
        let y = self.glu_of(&y, out, rewrite.output);
        self.end_stage();
        Ok((y, out))
    }

    fn band_encoder(&mut self, i: usize, x: &Tensor, bands: usize) -> Result<Tensor, Error> {
        let name = format!("encoder.{i}");
        let width = WIDTHS[i];
        let input = match i {
            0 => PARTS,
            i => WIDTHS[i - 1],
        };
        let conv = self.read(&format!("{name}.conv"), input, width, 8)?;
        let rewrite = self.read(&format!("{name}.rewrite"), width, 2 * width, 1)?;
        let out = bands / UP;
        let rows = Rows {
            seq: FRAMES,
            batch: 1,
        };
        let y = self.down(x, &conv, FRAMES, bands, out, rows);
        self.residual(&y, &name, width, out, FRAMES)?;
        let y = self.same(&y, &rewrite, out, FRAMES, 1, false);
        let y = self.glu_of(&y, out * FRAMES, rewrite.output);
        self.end_stage();
        Ok(y)
    }

    fn time_decoder(
        &mut self,
        i: usize,
        x: &Tensor,
        skip: &Tensor,
        length: usize,
        out: usize,
    ) -> Result<Tensor, Error> {
        let name = format!("tdecoder.{i}");
        let level = DEPTH - 1 - i;
        let width = WIDTHS[level];
        let output = match level {
            0 => 2 * STEMS,
            level => WIDTHS[level - 1],
        };
        let rewrite = self.read(&format!("{name}.rewrite"), width, 2 * width, 3)?;
        let up = self.read_transposed(&format!("{name}.conv_tr"), width, output)?;
        self.add(x, skip, length * width / 4);
        let y = self.same(x, &rewrite, 1, length, 1, false);
        let y = self.glu_of(&y, length, rewrite.output);
        self.residual(&y, &name, width, 1, length)?;
        let rows = Rows { seq: 1, batch: 0 };
        let y = self.up(&y, &up, 1, length, out, (rows, rows), level > 0);
        self.end_stage();
        Ok(y)
    }

    fn band_decoder(
        &mut self,
        i: usize,
        x: &Tensor,
        skip: &Tensor,
        bands: usize,
    ) -> Result<Tensor, Error> {
        let name = format!("decoder.{i}");
        let level = DEPTH - 1 - i;
        let width = WIDTHS[level];
        let output = match level {
            0 => PARTS * STEMS,
            level => WIDTHS[level - 1],
        };
        // Kernel 3 both ways: `[out][in][band][step]`, as three kernels after each other.
        let name_rewrite = format!("{name}.rewrite");
        let weight = self
            .weights
            .get(&format!("{name_rewrite}.weight"), &[2 * width, width, 3, 3])?;
        let mut by_step = vec![0.0; weight.len()];
        for o in 0..2 * width {
            for i in 0..width {
                for s in 0..9 {
                    by_step[(o * 9 + s) * width + i] = weight[(o * width + i) * 9 + s];
                }
            }
        }
        let mut rewrite = self.kernel(&Kernel {
            input: width,
            output: 2 * width,
            steps: 9,
            weight: by_step,
            bias: self
                .weights
                .get(&format!("{name_rewrite}.bias"), &[2 * width])?,
        });
        let weight_out = (9 * rewrite.groups_in * 4) as u32;
        rewrite.steps = 3;
        let up = self.read_transposed(&format!("{name}.conv_tr"), width, output)?;
        self.add(x, skip, bands * FRAMES * width / 4);
        let along = Rows {
            seq: 1,
            batch: FRAMES,
        };
        let y = self.tensor(bands * FRAMES, rewrite.groups_out);
        let params = Params {
            seq_in: FRAMES as u32,
            seq_out: FRAMES as u32,
            batch: bands as u32,
            steps: 3,
            stride: 1,
            dilation: 1,
            padding: 1,
            across: 3,
            groups_in: rewrite.groups_in as u32,
            groups_out: rewrite.groups_out as u32,
            in_seq: along.seq as u32,
            in_batch: along.batch as u32,
            out_seq: along.seq as u32,
            out_batch: along.batch as u32,
            in_row: rewrite.groups_in as u32,
            out_row: rewrite.groups_out as u32,
            weight_out,
            weight_in: 1,
            ..Params::default()
        };
        let buffers = [(1, x), (2, &y), (3, &rewrite.weight), (4, &rewrite.bias)];
        let size = (rewrite.groups_out, FRAMES.div_ceil(4), bands);
        self.tiled("convolve", params, &buffers, size);
        let y = self.glu_of(&y, bands * FRAMES, rewrite.output);
        self.end_stage();
        self.residual(&y, &name, width, bands, FRAMES)?;
        let rows = Rows {
            seq: FRAMES,
            batch: 1,
        };
        let out = match level {
            // What comes next works a frame at a time.
            0 => Rows {
                seq: 1,
                batch: BANDS,
            },
            _ => rows,
        };
        let y = self.up(&y, &up, FRAMES, bands, bands * UP, (rows, out), level > 0);
        self.end_stage();
        Ok(y)
    }

    /// A transformer layer over `rows` tokens; `memory`: another sequence, and its length.
    /// Bands attended to are thinned out to one frame in `key_stride`.
    fn attention(
        &mut self,
        name: &str,
        x: &Tensor,
        rows: usize,
        memory: Option<(&Tensor, usize)>,
    ) -> Result<Tensor, Error> {
        let groups = TOKEN / 4;
        let (kind, forward_norm) = match memory {
            Some(_) => ("cross_attn", "norm3"),
            None => ("self_attn", "norm2"),
        };
        let norm = self.norm(&format!("{name}.norm1"), TOKEN)?;
        let forward_norm = self.norm(&format!("{name}.{forward_norm}"), TOKEN)?;
        let norm_out = self.norm(&format!("{name}.norm_out"), TOKEN)?;
        let scale_attention = self.named(&format!("{name}.gamma_1.scale"), TOKEN)?;
        let scale_forward = self.named(&format!("{name}.gamma_2.scale"), TOKEN)?;
        let project = self.weights.get(
            &format!("{name}.{kind}.in_proj_weight"),
            &[3 * TOKEN, TOKEN],
        )?;
        let project_bias = self
            .weights
            .get(&format!("{name}.{kind}.in_proj_bias"), &[3 * TOKEN])?;
        let part = |plan: &Self, part: usize| {
            let size = TOKEN * TOKEN;
            plan.kernel(&Kernel {
                input: TOKEN,
                output: TOKEN,
                steps: 1,
                weight: project[part * size..(part + 1) * size].to_vec(),
                bias: project_bias[part * TOKEN..(part + 1) * TOKEN].to_vec(),
            })
        };
        let (to_q, to_k, to_v) = (part(self, 0), part(self, 1), part(self, 2));
        let to_out = self.read(&format!("{name}.{kind}.out_proj"), TOKEN, TOKEN, 1)?;
        let widen = self.read(&format!("{name}.linear1"), TOKEN, 4 * TOKEN, 1)?;
        let narrow = self.read(&format!("{name}.linear2"), 4 * TOKEN, TOKEN, 1)?;
        let nothing = self.constant(&[0.0; TOKEN]);

        let query = self.normalise_rows(x, &norm, rows);
        let (memory, tokens) = match memory {
            Some((memory, tokens)) => {
                let norm = self.norm(&format!("{name}.norm2"), TOKEN)?;
                (self.normalise_rows(memory, &norm, tokens), tokens)
            }
            None => (query.clone(), rows),
        };
        let q = self.same(&query, &to_q, 1, rows, 1, false);
        let (k, v, tokens) = if tokens == FRAMES * BOTTOM_BANDS && self.key_stride > 1 {
            let by_time = Rows {
                seq: BOTTOM_BANDS,
                batch: 1,
            };
            let frames = FRAMES.div_ceil(self.key_stride);
            let params = Params {
                stride: self.key_stride as u32,
                dilation: 1,
                across: 1,
                ..Params::default()
            };
            let (from, to) = ((FRAMES, by_time), (frames, by_time));
            let k = self.convolve(&memory, &to_k, BOTTOM_BANDS, from, to, params);
            let v = self.convolve(&memory, &to_v, BOTTOM_BANDS, from, to, params);
            (k, v, frames * BOTTOM_BANDS)
        } else {
            let k = self.same(&memory, &to_k, 1, tokens, 1, false);
            let v = self.same(&memory, &to_v, 1, tokens, 1, false);
            (k, v, tokens)
        };
        drop((query, memory));
        let scores = self.tensor(rows, tokens / 4);
        let mixed = self.tensor(rows, groups);
        let head = groups / HEADS;
        for h in 0..HEADS {
            let params = Params {
                seq_in: tokens as u32,
                seq_out: rows as u32,
                groups_in: head as u32,
                in_row: groups as u32,
                in_first: (h * head) as u32,
                scale: 1.0 / ((head * 4) as f32).sqrt(),
                ..Params::default()
            };
            let buffers = [(1, &q), (2, &scores), (3, &k)];
            let size = (tokens / 4, rows / 4, 1);
            self.tiled("scores", params, &buffers, size);
            self.step("softmax", params, &[(2, &scores)], rows);
            let params = Params {
                seq_in: rows as u32,
                seq_out: rows as u32,
                batch: 1,
                steps: 1,
                stride: 1,
                dilation: 1,
                across: 1,
                groups_in: (tokens / 4) as u32,
                groups_out: head as u32,
                in_seq: 1,
                out_seq: 1,
                in_row: (tokens / 4) as u32,
                out_row: groups as u32,
                out_first: (h * head) as u32,
                weight_out: 1,
                weight_in: groups as u32,
                weight_first: (h * head) as u32,
                ..Params::default()
            };
            let buffers = [(1, &scores), (2, &mixed), (3, &v), (4, &nothing)];
            let size = (head, rows.div_ceil(4), 1);
            self.tiled("convolve", params, &buffers, size);
            if h == HEADS / 2 - 1 {
                self.end_stage();
            }
        }
        drop((q, k, v, scores));
        let y = self.same(&mixed, &to_out, 1, rows, 1, false);
        drop(mixed);
        let out = self.copy(x, rows, groups);
        self.add_scaled(&out, &y, &scale_attention, rows, groups);
        drop(y);
        let y = self.normalise_rows(&out, &forward_norm, rows);
        let y = self.same(&y, &widen, 1, rows, 1, true);
        let y = self.same(&y, &narrow, 1, rows, 1, false);
        self.add_scaled(&out, &y, &scale_forward, rows, groups);
        self.normalise(&out, &norm_out, 1, rows, false);
        self.end_stage();
        Ok(out)
    }

    /// The whole network: its inputs and outputs.
    fn network(&mut self) -> Result<(Tensor, Tensor, Tensor, Tensor), Error> {
        let bands_in = self.tensor(BANDS * FRAMES, PARTS / 4);
        let time_in = self.tensor(SEGMENT, 1);
        let (mut x, mut xt) = (bands_in.clone(), time_in.clone());
        let mut bands = BANDS;
        let mut length = SEGMENT;
        let mut skips = Vec::new();
        for i in 0..DEPTH {
            let before = length;
            (xt, length) = self.time_encoder(i, &xt, length)?;
            x = self.band_encoder(i, &x, bands)?;
            bands /= UP;
            if i == 0 {
                let embedding = self
                    .weights
                    .get("freq_emb.embedding.weight", &[bands, WIDTHS[0]])?;
                let embedding = self.constant(&embedding);
                let count = bands * FRAMES * WIDTHS[0] / 4;
                let params = Params {
                    seq_out: FRAMES as u32,
                    groups_out: (WIDTHS[0] / 4) as u32,
                    count: count as u32,
                    scale: EMBEDDING_GAIN,
                    ..Params::default()
                };
                self.step("add_rows", params, &[(1, &embedding), (2, &x)], count);
            }
            skips.push((x.clone(), xt.clone(), before));
        }

        // Tokens: by time, then by band.
        let width = WIDTHS[DEPTH - 1];
        let groups = TOKEN / 4;
        let tokens = FRAMES * BOTTOM_BANDS;
        let steps = time_tokens();
        assert_eq!((bands, length), (BOTTOM_BANDS, steps));
        let by_band = Rows {
            seq: 1,
            batch: FRAMES,
        };
        let by_time = Rows {
            seq: BOTTOM_BANDS,
            batch: 1,
        };
        let plain = Params {
            stride: 1,
            dilation: 1,
            across: 1,
            ..Params::default()
        };
        let (wide_in, narrow_out) = ("channel_upsampler", "channel_downsampler");
        let project = self.read(wide_in, width, TOKEN, 1)?;
        let (from, to) = ((FRAMES, by_band), (FRAMES, by_time));
        x = self.convolve(&x, &project, BOTTOM_BANDS, from, to, plain);
        let norm = self.norm("crosstransformer.norm_in", TOKEN)?;
        x = self.normalise_rows(&x, &norm, tokens);
        let positions = self.constant(&band_positions());
        self.add(&x, &positions, tokens * groups);
        let project = self.read(&format!("{wide_in}_t"), width, TOKEN, 1)?;
        xt = self.same(&xt, &project, 1, steps, 1, false);
        let norm = self.norm("crosstransformer.norm_in_t", TOKEN)?;
        xt = self.normalise_rows(&xt, &norm, steps);
        let positions = self.constant(&time_positions(steps));
        self.add(&xt, &positions, steps * groups);
        self.end_stage();
        for i in 0..LAYERS {
            let cross = i % 2 == 1;
            let name = format!("crosstransformer.layers.{i}");
            let y = self.attention(&name, &x, tokens, cross.then_some((&xt, steps)))?;
            let name = format!("crosstransformer.layers_t.{i}");
            xt = self.attention(&name, &xt, steps, cross.then_some((&x, tokens)))?;
            x = y;
        }
        let project = self.read(narrow_out, TOKEN, width, 1)?;
        let (from, to) = ((FRAMES, by_time), (FRAMES, by_band));
        x = self.convolve(&x, &project, BOTTOM_BANDS, from, to, plain);
        let project = self.read(&format!("{narrow_out}_t"), TOKEN, width, 1)?;
        xt = self.same(&xt, &project, 1, steps, 1, false);

        for i in 0..DEPTH {
            let Some((skip, skip_t, before)) = skips.pop() else {
                unreachable!("as many decoders as encoders");
            };
            x = self.band_decoder(i, &x, &skip, bands)?;
            bands *= UP;
            xt = self.time_decoder(i, &xt, &skip_t, length, before)?;
            length = before;
        }
        Ok((bands_in, time_in, x, xt))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `DJ_STEM_MODEL=model.safetensors cargo test --release -p dj-separate -- --ignored`
    #[test]
    #[ignore = "needs a graphics card and the model"]
    fn a_lost_card_is_an_error() {
        let model = std::env::var_os("DJ_STEM_MODEL").expect("DJ_STEM_MODEL");
        let weights = Weights::read(std::path::Path::new(&model)).unwrap();
        for card in cards() {
            let network = Network::new(&card, &weights, 1).unwrap();
            let bands = vec![0.1; BANDS * FRAMES * PARTS];
            let time = vec![0.1; SEGMENT * 2];
            assert!(network.run(&bands, &time, &mut || true).is_ok());
            let stopped = network.run(&bands, &time, &mut || false);
            assert!(matches!(stopped, Err(Error::Stopped)));
            assert!(network.run(&bands, &time, &mut || true).is_ok());
            // Lost half way through.
            let mut layers = 0;
            let result = network.run(&bands, &time, &mut || {
                layers += 1;
                if layers == 10 {
                    network.device.destroy();
                }
                true
            });
            assert!(matches!(result, Err(Error::Gpu(_))), "{}", card.name);
            let again = network.run(&bands, &time, &mut || true);
            assert!(matches!(again, Err(Error::Gpu(_))));
        }
    }
}
