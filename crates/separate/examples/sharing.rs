// SPDX-FileCopyrightText: 2026 Will McDonald
// SPDX-License-Identifier: GPL-3.0-or-later

//! How long drawing waits while a graphics card separates: a small job, 60 times a
//! second, on a device of its own, with and without a separation going on.
//!
//!     cargo run --release -p dj-separate --example sharing -- model.safetensors CARD DRAWING_CARD

#![allow(clippy::print_stdout)]

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use dj_separate::{Device, Job, Quality, Separator};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let card = args[2].parse::<usize>().expect("a card's number");
    let drawing = args[3].parse::<usize>().expect("a card's number");
    let cards = dj_separate::cards();
    println!(
        "separating on {}, drawing on {}",
        cards[card].name, cards[drawing].name
    );
    let name = cards[drawing].name.clone();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.enumerate_adapters(wgpu::Backends::PRIMARY))
        .into_iter()
        .find(|a| a.get_info().name == name)
        .expect("the card");
    let (device, queue) =
        pollster::block_on(adapter.request_device(&Default::default())).expect("a device");
    let size = wgpu::Extent3d {
        width: 1920,
        height: 1080,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    let frame = || {
        let mut encoder = device.create_command_encoder(&Default::default());
        for _ in 0..4 {
            encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations::default(),
                })],
                ..Default::default()
            });
        }
        let submission = queue.submit([encoder.finish()]);
        let started = Instant::now();
        device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: None,
            })
            .expect("drawn");
        started.elapsed()
    };
    let measure = |what: &str| {
        let mut times: Vec<f64> = (0..240)
            .map(|_| {
                std::thread::sleep(Duration::from_millis(16));
                frame().as_secs_f64() * 1e3
            })
            .collect();
        times.sort_by(f64::total_cmp);
        let late = times.iter().filter(|t| **t > 12.0).count();
        println!(
            "{what}: median {:.1} ms, 95% {:.1} ms, worst {:.1} ms, {late} of 240 over 12 ms",
            times[120], times[228], times[239]
        );
    };
    measure("alone");
    let stop = Arc::new(AtomicBool::new(false));
    let stopping = Arc::clone(&stop);
    let device_kind = Device::Gpu(cards[card].clone());
    let separator = Separator::new(
        Path::new(&args[1]),
        &device_kind,
        Quality::Standard,
        5,
        5,
        || (),
    )
    .expect("model");
    let worker = std::thread::spawn(move || {
        let quiet = true;
        let mut segments = 0;
        while !stopping.load(Ordering::Relaxed) {
            let noise =
                (0..Quality::Standard.unit() * 20 * 2).map(|i| ((i * 7919) % 101) as f32 * 0.001);
            let mut job = Job::new(noise.collect(), Quality::Standard);
            while !stopping.load(Ordering::Relaxed) {
                match job.step(&separator, 0, quiet, || true) {
                    Ok(Some(_)) => segments += 1,
                    Ok(None) => break,
                    Err(err) => panic!("{err}"),
                }
            }
        }
        segments
    });
    std::thread::sleep(Duration::from_secs(1));
    measure("separating");
    stop.store(true, Ordering::Relaxed);
    println!("{} segments meanwhile", worker.join().expect("worker"));
}
