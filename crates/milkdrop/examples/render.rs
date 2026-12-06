//! Render presets headless and save the last frame as PNG.
//! `cargo run -p milkdrop --example render -- <out_dir> <frames> <preset.milk>...`

use std::path::PathBuf;

fn main() {
    env_logger::init();
    let args: Vec<String> = std::env::args().collect();
    let out = PathBuf::from(&args[1]);
    let frames: usize = args[2].parse().unwrap();
    let presets = &args[3..];
    std::fs::create_dir_all(&out).unwrap();
    let (w, h) = (640u32, 480u32);

    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    let adapter =
        pollster::block_on(instance.request_adapter(&Default::default())).expect("adapter");
    let (device, queue) =
        pollster::block_on(adapter.request_device(&Default::default())).expect("device");
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = target.create_view(&Default::default());
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: (w * h * 4) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    let mut settings = milkdrop::Settings::default();
    if let Ok(appdata) = std::env::var("APPDATA") {
        settings
            .texture_dirs
            .push(PathBuf::from(appdata).join("WACUP/Plugins/Milkdrop2/textures"));
    }
    let mut engine = milkdrop::Engine::new(device.clone(), queue.clone(), format, w, h, settings);
    let mut phase = 0.0f32;
    for p in presets {
        let path = PathBuf::from(p);
        let preset = milkdrop::Preset::load(&path).unwrap();
        let name = preset.name.clone();
        let t0 = std::time::Instant::now();
        engine.load_preset(preset, path.parent(), 0.0);
        let load = t0.elapsed();
        let t0 = std::time::Instant::now();
        for f in 0..frames {
            // synthetic music: a beating bass tone plus noise-ish highs
            let beat = if (f / 15) % 2 == 0 { 0.8 } else { 0.2 };
            let samples: Vec<f32> = (0..576)
                .map(|_| {
                    phase += 1.0;
                    beat * (phase * 0.03).sin() * 0.7
                        + 0.2 * (phase * 0.9).sin() * (phase * 0.013).cos()
                })
                .collect();
            engine.render(&samples, &samples, 1.0 / 60.0, &view);
        }
        device.poll(wgpu::PollType::wait_indefinitely()).ok();
        let per_frame = t0.elapsed() / frames as u32;
        let mut enc = device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(w * 4),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        queue.submit([enc.finish()]);
        readback.slice(..).map_async(wgpu::MapMode::Read, |_| {});
        device.poll(wgpu::PollType::wait_indefinitely()).ok();
        let data = readback
            .slice(..)
            .get_mapped_range()
            .expect("mapped")
            .to_vec();
        readback.unmap();
        let file = out.join(format!(
            "{}.png",
            name.replace(|c: char| !c.is_alphanumeric() && c != ' ' && c != '-', "_")
        ));
        image::save_buffer(&file, &data, w, h, image::ColorType::Rgba8).unwrap();
        println!(
            "{name}: load {load:?}, {per_frame:?}/frame -> {}",
            file.display()
        );
    }
}
