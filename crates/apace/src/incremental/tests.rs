use anyrender::{PaintScene, Scene};
use kurbo::{Affine, RoundedRect};
use peniko::{Color, Fill};
use wgpu::util::TextureBlitter;

use super::*;

fn device() -> DeviceHandle {
    let ctx = WGPUContext::new();
    let handle = pollster::block_on(DeviceHandle::new_from_compatible_surface(
        ctx.instance.clone(),
        None,
        None,
        None,
    ))
    .unwrap();
    let info = handle.adapter.get_info();
    eprintln!("adapter {:?} {:?}", info.name, info.backend);
    handle
}

fn texture(d: &DeviceHandle, width: u32, height: u32) -> wgpu::TextureView {
    output_texture(d, width, height, wgpu::TextureUsages::COPY_DST)
}
fn output_texture(
    d: &DeviceHandle,
    width: u32,
    height: u32,
    extra: wgpu::TextureUsages,
) -> wgpu::TextureView {
    d.device
        .create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: extra
                | wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        })
        .create_view(&Default::default())
}
fn wait(d: &DeviceHandle) {
    d.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
}
fn read(d: &DeviceHandle, t: &wgpu::TextureView) -> Vec<u8> {
    let size = t.texture().size();
    let stride = size.width * 4;
    assert_eq!(stride % 256, 0);
    let buf = d.device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(stride * size.height),
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let mut e = d.device.create_command_encoder(&Default::default());
    e.copy_texture_to_buffer(
        t.texture().as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buf,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: None,
            },
        },
        size,
    );
    d.queue.submit([e.finish()]);
    buf.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
    wait(d);
    buf.slice(..).get_mapped_range().unwrap().to_vec()
}

fn sample(x: f64, layer: bool) -> Scene {
    let mut s = Scene::new();
    let mask = RoundedRect::new(4., 3., 241., 109., 16.);
    if layer {
        s.push_layer(
            Fill::NonZero,
            peniko::BlendMode::default(),
            0.65,
            Affine::IDENTITY,
            &mask,
            None,
            None,
        );
    } else {
        s.push_clip_layer(Fill::NonZero, Affine::IDENTITY, &mask);
    }
    for (left, color) in [
        (16., Color::BLACK),
        (x, Color::from_rgba8(220, 40, 30, 150)),
        (142., Color::from_rgba8(44, 88, 195, 100)),
    ] {
        s.fill(
            Fill::NonZero,
            Affine::translate((left, 6.5)),
            color,
            None,
            &RoundedRect::new(0., 0., 51.25, 46.5, 11.),
        );
    }
    s.pop_layer();
    s
}

#[test]
#[ignore = "requires a GPU adapter"]
fn gpu_pixels_and_history() {
    let d = device();
    let mut local = Engine::new(&d, 256, 128);
    let mut full = Engine::new(&d, 256, 128);
    full.shadow = true;
    let a = texture(&d, 256, 128);
    let b = texture(&d, 256, 128);
    let mut scenes = vec![
        sample(3., false),
        sample(3., false),
        sample(148.75, false),
        sample(155., false),
        sample(9., false),
        sample(9., true),
        sample(9., false),
    ];
    let mut deletion = sample(9., false);
    deletion.commands.remove(2);
    scenes.push(deletion);
    scenes.push(sample(65., false));
    for (i, s) in scenes.into_iter().enumerate() {
        let reference = full.present(&d, &b, s.clone());
        full.finish(reference, true);
        let pending = local.present(&d, &a, s);
        local.finish(pending, true);
        let left = read(&d, &a);
        let right = read(&d, &b);
        assert!(right.iter().any(|v| *v != 255));
        if let Some(j) = left.iter().zip(&right).position(|(l, r)| l != r) {
            panic!(
                "frame {i} pixel {},{} differs {} vs {} {:?}",
                j / 4 % 256,
                j / 4 / 256,
                left[j],
                right[j],
                local.stats
            );
        }
        if i == 2 {
            assert_eq!(local.stats.regions, 2);
        }
    }
    assert_eq!(local.stats.reused_frames, 1);
    assert_eq!(local.stats.full_frames, 3);
    assert_eq!(local.stats.partial_frames, 5);
    let lost = local.present(&d, &a, sample(22., false));
    local.finish(lost, false);
    assert_eq!(local.stats.failed_frames, 1);
    let retry = local.present(&d, &a, sample(65., false));
    local.finish(retry, true);
    assert_eq!(local.stats.full_frames, 4);
    assert!(read(&d, &a) == read(&d, &b));
    local.resize(&d, 320, 160);
    let resized = texture(&d, 320, 160);
    let pending = local.present(&d, &resized, sample(65., false));
    local.finish(pending, true);
    assert_eq!(local.stats.full_frames, 5);
    let d2 = device();
    let mut fresh = Engine::new(&d2, 320, 160);
    let target = texture(&d2, 320, 160);
    let pending = fresh.present(&d2, &target, sample(65., false));
    fresh.finish(pending, true);
    assert!(read(&d, &resized) == read(&d2, &target));
}

#[test]
#[ignore = "manual release benchmark with GPU drain and full-size blit"]
fn gpu_cost() {
    use std::time::Instant;
    let d = device();
    // 0 fused shader fallback, 1 previous incremental, 2 direct, 3 native copy.
    let mut engines = std::array::from_fn::<_, 4, _>(|_| Engine::new(&d, 1280, 720));
    let targets = std::array::from_fn::<_, 4, _>(|i| {
        if i == 0 {
            output_texture(&d, 1280, 720, wgpu::TextureUsages::empty())
        } else {
            texture(&d, 1280, 720)
        }
    });
    let output = texture(&d, 1280, 720);
    let blit = TextureBlitter::new(&d.device, FORMAT);
    for case in ["static", "hover", "scroll"] {
        let mut samples = std::array::from_fn::<_, 4, _>(|_| Vec::new());
        for i in 0..110 {
            for j in 0..4 {
                let mode = (i + j) % 4;
                let start = Instant::now();
                let engine = &mut engines[mode];
                if mode == 2 {
                    engine.render(&d, &targets[mode], false, |p| {
                        p.fill(
                            Fill::NonZero,
                            Affine::IDENTITY,
                            Color::WHITE,
                            None,
                            &kurbo::Rect::new(0., 0., 1280., 720.),
                        );
                        grid(p, case, i);
                    });
                } else {
                    let mut scene = Scene::new();
                    grid(&mut scene, case, i);
                    let pending = if mode == 1 {
                        let pending = engine.draw(&d, &targets[mode], scene);
                        let mut e = d.device.create_command_encoder(&Default::default());
                        blit.copy(&d.device, &mut e, &targets[mode], &output);
                        d.queue.submit([e.finish()]);
                        pending
                    } else {
                        engine.present(&d, &targets[mode], scene)
                    };
                    engine.finish(pending, true);
                }
                wait(&d);
                if i >= 10 {
                    samples[mode].push(start.elapsed().as_secs_f64() * 1e6);
                }
            }
        }
        assert!(read(&d, &targets[2]) == read(&d, &targets[1]));
        assert!(read(&d, &output) == read(&d, &targets[1]));
        assert!(read(&d, &targets[0]) == read(&d, &targets[1]));
        assert!(read(&d, &targets[3]) == read(&d, &targets[2]));
        if case == "scroll" {
            assert!(engines[3].stats.scroll_frames >= 109);
        }
        for (i, mut times) in samples.into_iter().enumerate() {
            times.sort_by(f64::total_cmp);
            eprintln!(
                "{case} mode={i} median={:.1}us p95={:.1}us {:?}",
                times[49], times[94], engines[i].stats
            );
        }
    }
}

fn clipped_cards(scene: &mut impl PaintScene, pass: usize) {
    for j in 0..360 {
        let tx = Affine::translate((64. * (j % 20) as f64, 40. * (j / 20) as f64));
        scene.push_clip_layer(Fill::NonZero, tx, &RoundedRect::new(1., 1., 62., 38., 8.));
        scene.push_clip_layer(Fill::NonZero, tx, &RoundedRect::new(4., 4., 58., 36., 7.));
        let color = if (j == 122 || j == 318) && pass % 2 == 1 {
            Color::BLACK
        } else {
            Color::from_rgba8(45, 110, 170, 165)
        };
        scene.fill(
            Fill::NonZero,
            tx,
            color,
            None,
            &kurbo::Rect::new(0., 0., 64., 40.),
        );
        scene.pop_layer();
        scene.pop_layer();
    }
}

#[test]
#[ignore = "manual release comparison with nested clips and GPU drain"]
fn gpu_clip_cost() {
    use std::time::Instant;
    let d = device();
    let mut engines = std::array::from_fn::<_, 3, _>(|_| Engine::new(&d, 1280, 720));
    engines[0].linear_replay = true;
    let targets = std::array::from_fn::<_, 3, _>(|_| texture(&d, 1280, 720));
    let mut times = [Vec::new(), Vec::new(), Vec::new()];
    for i in 0..110 {
        for j in 0..3 {
            let mode = (i + j) % 3;
            let e = &mut engines[mode];
            let start = Instant::now();
            let mut scene = if mode == 2 {
                e.take_recording().scene
            } else {
                Scene::new()
            };
            scene.commands.clear();
            if mode == 2 && i >= 2 {
                assert!(scene.commands.capacity() >= 1800);
            }
            clipped_cards(&mut scene, i);
            let pending = e.present(&d, &targets[mode], scene);
            e.finish(pending, true);
            wait(&d);
            if i >= 10 {
                times[mode].push(start.elapsed().as_secs_f64() * 1e6);
            }
        }
        if matches!(i, 1 | 2 | 109) {
            let mut full = Engine::new(&d, 1280, 720);
            full.shadow = true;
            let target = texture(&d, 1280, 720);
            let mut scene = Scene::new();
            clipped_cards(&mut scene, i);
            let p = full.present(&d, &target, scene);
            full.finish(p, true);
            let reference = read(&d, &target);
            for t in &targets {
                assert!(read(&d, t) == reference);
            }
        }
    }
    for (mode, samples) in times.iter_mut().enumerate() {
        samples.sort_by(f64::total_cmp);
        let stats = engines[mode].stats;
        assert_eq!(stats.regions, 2);
        assert_eq!(stats.replayed, if mode == 0 { 2882 } else { 10 });
        eprintln!(
            "clips mode={mode} median={:.1} p95={:.1} replayed={}",
            samples[49], samples[94], stats.replayed
        );
    }
}

fn grid(scene: &mut impl PaintScene, case: &str, i: usize) {
    for j in 0..360 {
        let x = 64. * (j % 20) as f64;
        let y = 40. * (j / 20) as f64
            - if case == "scroll" {
                (i % 18) as f64
            } else {
                0.
            };
        let c = if case == "hover" && j == 122 && i % 2 == 1 {
            Color::BLACK
        } else {
            Color::from_rgba8(45, 110, 170, 165)
        };
        scene.fill(
            Fill::NonZero,
            Affine::translate((x, y)),
            c,
            None,
            &RoundedRect::new(1., 1., 62., 38., 8.),
        );
    }
}

#[cfg(all(windows, not(feature = "shell-cpu")))]
#[test]
#[ignore = "requires a Windows desktop and GPU"]
fn native_surface() {
    use glory_ui::{text, view};
    use wingy::application::ApplicationHandler;
    use wingy::event::WindowEvent;
    use wingy::event_loop::{ActiveEventLoop, EventLoop};
    use wingy::platform::windows::EventLoopBuilderExtWindows;
    use wingy::window::WindowId;

    use super::super::{Shell, WindowApp, WindowAttributes};
    struct Driver(Shell);
    impl ApplicationHandler for Driver {
        fn can_create_surfaces(&mut self, el: &dyn ActiveEventLoop) {
            self.0.can_create_surfaces(el);
            let (&id, v) = self.0.inner.windows.iter_mut().next().unwrap();
            assert!(v.complete_resume());
            // Drive hidden-window draws synchronously without showing a test window.
            v.is_visible = true;
            // Resume already filled the first buffer. Two more draws must
            // be enough to reuse it, even before any prepare event.
            for _ in 0..2 {
                v.redraw();
            }
            let first = v.renderer.damage_stats().unwrap();
            eprintln!("initial {first:?}");
            assert!(first.reused_frames >= 1);
            // The pinned engine has no group sink yet.
            if std::env::var_os("GLORY_REQUIRE_SHARED_GROUPS").is_some() {
                assert!(first.group_hits > 0 && first.skipped_recordings >= 4);
                assert!(first.skipped_comparisons >= 4);
            }
            assert_eq!(self.0.redraw_if_changed(id), Some(false));
            let idle = self.0.damage_stats(id).unwrap();
            assert_eq!(idle.skipped_frames, 1);
            assert_eq!(idle.reused_frames, first.reused_frames);
            assert_eq!(idle.texture_copies, first.texture_copies);
            let drawn = self.0.window_stats(id).unwrap().drawn_frames;
            assert_eq!(self.0.redraw_if_changed(id), Some(false));
            let repeated = self.0.damage_stats(id).unwrap();
            if std::env::var_os("GLORY_REQUIRE_STATIC_REUSE").is_some() {
                assert_eq!(
                    repeated.unrecorded_frames,
                    idle.unrecorded_frames + 1,
                    "{repeated:?}"
                );
                assert_eq!(self.0.window_stats(id).unwrap().drawn_frames, drawn);
            }
            assert_eq!(repeated.skipped_frames, 2);
            let v = self.0.inner.windows.get_mut(&id).unwrap();
            v.downcast_doc_mut::<WindowApp>()
                .renderer()
                .set_css(".probe{width:72px;height:32px;background:blue}");
            assert_eq!(self.0.redraw_if_changed(id), Some(true));
            let changed = self.0.damage_stats(id).unwrap();
            eprintln!("updated {changed:?}");
            assert!(changed.partial_frames > 0 && changed.damage_pixels < changed.blit_pixels);
            assert_eq!(self.0.redraw_if_changed(id), Some(false));
            let v = self.0.inner.windows.get_mut(&id).unwrap();
            v.is_visible = false;
            assert_eq!(self.0.redraw_if_changed(id), Some(false));
            let v = self.0.inner.windows.get_mut(&id).unwrap();
            v.is_visible = true;
            self.0.window_event(el, id, WindowEvent::RedrawRequested);
            let v = self.0.inner.windows.get_mut(&id).unwrap();
            assert_eq!(
                v.renderer.damage_stats().unwrap().reused_frames,
                first.reused_frames + 1
            );
            assert_eq!(self.0.redraw_if_changed(id), Some(false));
            assert!(self.0.set_damage_shadow(id, true));
            assert_eq!(self.0.redraw_if_changed(id), Some(true));
            let v = self.0.inner.windows.get_mut(&id).unwrap();
            let shadow = v.renderer.damage_stats().unwrap();
            assert_eq!(shadow.full_frames, changed.full_frames + 1);
            assert_eq!(shadow.damage_pixels, 0);
            assert_eq!(shadow.commands, shadow.replayed);
            v.renderer.set_damage_shadow(false);
            v.renderer.invalidate_history();
            assert_eq!(self.0.redraw_if_changed(id), Some(true));
            let v = self.0.inner.windows.get_mut(&id).unwrap();
            assert_eq!(
                v.renderer.damage_stats().unwrap().full_frames,
                shadow.full_frames + 1
            );
            v.suspend();
            assert!(v.renderer.damage_stats().is_none());
            v.resume();
            assert!(v.complete_resume());
            assert_eq!(self.0.damage_stats(id).unwrap().full_frames, 1);
            assert_eq!(self.0.window_stats(id).unwrap().presented_frames, None);
            self.0.window_event(el, id, WindowEvent::CloseRequested);
            assert_eq!(self.0.redraw_if_changed(id), None);
            el.exit();
        }
        fn window_event(&mut self, _: &dyn ActiveEventLoop, _: WindowId, _: WindowEvent) {}
    }
    let events = EventLoop::builder().with_any_thread(true).build().unwrap();
    let mut shell = Shell::from_event_loop(events);
    let events = shell.take_event_loop().unwrap();
    let app = WindowApp::new();
    app.renderer()
        .set_css(".probe{width:72px;height:32px;background:red}");
    let card = || view().class("probe");
    app.mount(view().fill((card(), card(), card(), card(), text().content("Glory"))))
        .unwrap();
    shell.add_window(
        app,
        WindowAttributes::default()
            .with_visible(false)
            .with_surface_size(wingy::dpi::PhysicalSize::new(640, 480)),
    );
    events.run_app(Driver(shell)).unwrap();
}

#[test]
#[ignore = "requires a GPU adapter and system fonts"]
fn document_text_and_dynamic_texture() {
    use anyrender::recording::RenderCommand;
    let d = device();
    let mut local = Engine::new(&d, 256, 128);
    let mut direct = Engine::new(&d, 256, 128);
    let a = texture(&d, 256, 128);
    let b = texture(&d, 256, 128);
    let app = super::super::WindowApp::new();
    let renderer = app.renderer();
    renderer.set_viewport(256, 128, 1.).unwrap();
    app.mount(
        glory_ui::view()
            .class("probe")
            .fill(glory_ui::text().content("Glory 0123")),
    )
    .unwrap();
    for color in ["red", "blue", "green"] {
        renderer.set_css(&format!("html{{background:white}}.probe{{background:{color};width:100px;height:30px;border-radius:7px;overflow:hidden}}"));
        let mut s = Scene::new();
        renderer.paint(&mut s);
        assert!(
            s.commands
                .iter()
                .any(|c| matches!(c, RenderCommand::GlyphRun(_)))
        );
        let pending = local.present(&d, &a, s);
        local.finish(pending, true);
        direct.render(&d, &b, false, |p| {
            renderer.paint(p);
        });
        assert!(read(&d, &a) == read(&d, &b), "text on {color}");
    }
    assert_eq!(local.stats.partial_frames, 2);

    // Reuse the same resource ID while modifying its pixels on the device.
    let id = record::register(&mut local.textures, Box::new(b.clone())).unwrap();
    let mut previous = Vec::new();
    for color in [Color::BLACK, Color::WHITE] {
        let rect = kurbo::Rect::new(0., 0., 256., 128.);
        direct.render(&d, &b, false, |p| {
            p.fill(Fill::NonZero, Affine::IDENTITY, color, None, &rect)
        });
        let mut s = Scene::new();
        let brush = anyrender::PaintRef::Resource(peniko::ImageBrush {
            image: id,
            sampler: Default::default(),
        });
        s.fill(Fill::NonZero, Affine::IDENTITY, brush, None, &rect);
        let pending = local.present(&d, &a, s);
        local.finish(pending, true);
        let current = read(&d, &a);
        assert!(current == read(&d, &b) && current != previous);
        previous = current;
    }
    assert_eq!(local.stats.full_frames, 3);
    assert_eq!(local.stats.direct_frames, 2);
    assert_eq!(local.stats.blit_pixels, 0);
}

fn scrolling(offset: (f64, f64), inset: bool) -> Scene {
    let mut s = Scene::new();
    s.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        Color::from_rgb8(170, 218, 232),
        None,
        &kurbo::Rect::new(0., 0., 256., 128.),
    );
    if inset {
        s.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            Color::BLACK,
            None,
            &kurbo::Rect::new(0., 0., 256., 10.),
        );
        s.push_clip_layer(
            Fill::NonZero,
            Affine::IDENTITY,
            &kurbo::Rect::new(14., 18., 228., 115.),
        );
    }
    for j in 0..28 {
        let x = 40. * (j % 7) as f64 - 12. + offset.0;
        let y = 35. * (j / 7) as f64 - 6. + offset.1;
        s.fill(
            Fill::NonZero,
            Affine::translate((x, y)),
            Color::from_rgba8(110, 65, 170, 146),
            None,
            &RoundedRect::new(0., 0., 42.5, 38.5, 6.),
        );
    }
    if inset {
        s.pop_layer();
    }
    s
}

#[test]
fn reject_inconsistent_scroll() {
    use super::damage::Frame;
    use super::scroll::Scroll;
    let r = kurbo::Rect::new(0., 0., 256., 128.);
    let base = Frame::new(scrolling((0., 0.), true), r);
    for shift in [(0., 0.5), (0., 90.), (2., 1.)] {
        assert!(Scroll::detect(&base, &mut Frame::new(scrolling(shift, true), r), r).is_none());
    }
    let mut changed = scrolling((0., -4.), true);
    changed.commands[6] = base.scene.commands[6].clone();
    assert!(Scroll::detect(&base, &mut Frame::new(changed, r), r).is_none());
    let mut changed = scrolling((0., -4.), true);
    changed.commands.swap(5, 6);
    assert!(Scroll::detect(&base, &mut Frame::new(changed, r), r).is_none());
    let mut with_overlay = scrolling((0., -4.), true);
    let mut old = scrolling((0., 0.), true);
    for s in [&mut old, &mut with_overlay] {
        s.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            Color::BLACK,
            None,
            &kurbo::Rect::new(85., 70., 92., 78.),
        );
    }
    assert!(Scroll::detect(&Frame::new(old, r), &mut Frame::new(with_overlay, r), r).is_none());
}

#[test]
#[ignore = "requires a GPU adapter"]
fn gpu_scroll() {
    let d = device();
    let mut local = Engine::new(&d, 256, 128);
    let mut full = Engine::new(&d, 256, 128);
    full.shadow = true;
    let a = texture(&d, 256, 128);
    let b = output_texture(&d, 256, 128, wgpu::TextureUsages::empty());
    for inset in [false, true] {
        local.invalidate();
        for (i, shift) in [
            (0., 0.),
            (0., -1.),
            (0., 5.),
            (7., 5.),
            (-3., 5.),
            (-3., 5.),
            (-3., 5.5),
        ]
        .into_iter()
        .enumerate()
        {
            let s = scrolling(shift, inset);
            let reference = full.present(&d, &b, s.clone());
            full.finish(reference, true);
            let before = local.stats.scroll_frames;
            let pending = local.present(&d, &a, s);
            local.finish(pending, true);
            assert_eq!(
                local.stats.scroll_frames - before,
                u64::from((1..=2).contains(&i))
            );
            let left = read(&d, &a);
            let right = read(&d, &b);
            if let Some(j) = left.iter().zip(&right).position(|(l, r)| l != r) {
                panic!(
                    "inset {inset} shift {shift:?} pixel {},{} differs {} vs {} {:?}",
                    j / 4 % 256,
                    j / 4 / 256,
                    left[j],
                    right[j],
                    local.stats
                );
            }
        }
        let pending = local.present(&d, &a, scrolling((-3., 6.5), inset));
        local.finish(pending, false);
        let pending = local.present(&d, &a, scrolling((-3., 5.5), inset));
        local.finish(pending, true);
        assert_eq!(local.stats.damage_pixels, 256 * 128);
        assert!(read(&d, &a) == read(&d, &b));
    }
    assert_eq!(local.stats.texture_copies, 16);
    assert_eq!(full.stats.texture_copies, 0);
    local.invalidate();
    for dx in [0., -3., 4.] {
        let mut scene = Scene::new();
        for j in 0..8 {
            scene.fill(
                Fill::NonZero,
                Affine::translate((dx + 32. * j as f64, 0.)),
                Color::BLACK,
                None,
                &kurbo::Rect::new(0., 0., 28., 120.),
            );
        }
        let before_scrolls = local.stats.scroll_frames;
        let p = local.present(&d, &a, scene.clone());
        local.finish(p, true);
        let p = full.present(&d, &b, scene.clone());
        full.finish(p, true);
        assert!(read(&d, &a) == read(&d, &b));
        if dx != 0. {
            assert_eq!(local.stats.scroll_frames, before_scrolls + 1);
            assert_eq!(local.stats.history_copy_pixels, 0);
        }
    }
    // A horizontal ring must return to logical coordinates before a curved
    // edit, even though the original scrolling scene only used rectangles.
    let mut edited = Scene::new();
    for j in 0..8 {
        let tx = Affine::translate((4. + 32. * j as f64, 0.));
        if j == 3 {
            edited.fill(
                Fill::NonZero,
                tx,
                Color::BLACK,
                None,
                &RoundedRect::new(0.25, 0.5, 27.75, 119.5, 8.5),
            );
        } else {
            edited.fill(
                Fill::NonZero,
                tx,
                Color::BLACK,
                None,
                &kurbo::Rect::new(0., 0., 28., 120.),
            );
        }
    }
    let pending = local.present(&d, &a, edited.clone());
    local.finish(pending, true);
    let pending = full.present(&d, &b, edited);
    full.finish(pending, true);
    assert_eq!(local.stats.history_copy_pixels, 256 * 128);
    assert!(read(&d, &a) == read(&d, &b));

    // Non-COPY_DST targets cannot unwrap a ring buffer via native copies and
    // must keep exercising the spare-texture Scroll::copy fallback.
    let mut blitted = Engine::new(&d, 256, 128);
    let non_copy_dst = output_texture(&d, 256, 128, wgpu::TextureUsages::empty());
    for dx in [0., -3., 4.] {
        let mut scene = Scene::new();
        for j in 0..8 {
            scene.fill(
                Fill::NonZero,
                Affine::translate((dx + 32. * j as f64, 0.)),
                Color::BLACK,
                None,
                &kurbo::Rect::new(0., 0., 28., 120.),
            );
        }
        let p = blitted.present(&d, &non_copy_dst, scene.clone());
        blitted.finish(p, true);
        let p = full.present(&d, &b, scene);
        full.finish(p, true);
        assert!(read(&d, &non_copy_dst) == read(&d, &b));
        if dx != 0. {
            assert!(blitted.stats.history_copy_pixels > 0);
        }
    }
}

#[test]
#[ignore = "requires a GPU adapter and system fonts"]
fn gpu_document_scroll() {
    use glory_render::Action;
    use glory_ui::{text, view};
    let app = super::super::WindowApp::new();
    let renderer = app.renderer();
    renderer.set_viewport(256, 128, 1.).unwrap();
    renderer.set_css("html{background:white} .port{width:192px;height:80px;overflow:auto} .row{width:174px;height:24px;background:#dee; margin-bottom:2px}");
    let reference = app.app().scope().cage(None);
    let row = |name: &'static str| view().class("row").fill(text().content(name));
    app.mount(view().class("port").node_ref(reference).fill((
        row("First"),
        row("Second"),
        row("Third"),
        row("Fourth"),
        row("Fifth"),
        row("Sixth"),
    )))
    .unwrap();
    let d = device();
    let mut local = Engine::new(&d, 256, 128);
    let mut full = Engine::new(&d, 256, 128);
    full.shadow = true;
    let a = texture(&d, 256, 128);
    let b = texture(&d, 256, 128);
    for y in [0., 1., 2., 3., 7., 5., 4., 30., 31.] {
        app.app()
            .scope()
            .action(Action::ScrollTo {
                node: reference.get().unwrap(),
                x: 0.,
                y,
            })
            .unwrap();
        app.app().flush().unwrap();
        let mut scene = Scene::new();
        renderer.paint(&mut scene);
        let mut recorder = Recorder::new(local.take_recording(), &mut local.textures, &d);
        renderer.paint(&mut recorder);
        let recorded = recorder.finish();
        assert_eq!(scene.commands, recorded.scene.commands, "scroll y={y}");
        let p = full.present(&d, &b, scene);
        full.finish(p, true);
        let p = local.present(&d, &a, recorded);
        local.finish(p, true);
        if y == 1. {
            assert_eq!(local.stats.damage_pixels, 192);
        }
        if y == 30. {
            assert_eq!(local.stats.history_copy_pixels, 0);
        }
        assert!(read(&d, &a) == read(&d, &b), "scroll y={y}");
    }
    assert_eq!(local.stats.scroll_frames, 7);
}

#[test]
#[ignore = "requires a GPU adapter for the recorder context"]
fn recorder_replaces_mixed_slots_and_truncates_after_reset() {
    let d = device();
    let mut textures = record::Textures::default();
    let mut spare = sample(7., false);
    for pass in 0..5 {
        let mut expected = sample(38. + pass as f64, pass == 1);
        if pass == 2 {
            expected.commands.remove(1);
        }
        if pass == 3 {
            expected
                .commands
                .insert(0, sample(5., false).commands.remove(1));
            expected.draw_box_shadow(
                Affine::IDENTITY,
                kurbo::Rect::new(0., 0., 4., 8.),
                Color::BLACK,
                1.,
                2.,
            );
        }
        if pass == 4 {
            expected.reset();
        }
        let mut r = Recorder::new(spare, &mut textures, &d);
        r.pop_layer();
        r.reset();
        for cmd in &expected.commands {
            record::replay(&mut r, cmd);
        }
        spare = r.finish().scene;
        assert_eq!(spare, expected);
    }
}

#[test]
#[ignore = "manual Release recording comparison using system fonts and a device context"]
fn recorder_cost() {
    use std::time::Instant;

    use anyrender::recording::RenderCommand as Cmd;
    let app = super::super::WindowApp::new();
    let renderer = app.renderer();
    renderer.set_viewport(256, 128, 1.).unwrap();
    app.mount(glory_ui::view().fill(glory_ui::text().content("Glory")))
        .unwrap();
    let mut source = Scene::new();
    renderer.paint(&mut source);
    let mut text = source
        .commands
        .into_iter()
        .find(|c| matches!(c, Cmd::GlyphRun(_)))
        .unwrap();
    let d = device();
    let mut textures = record::Textures::default();
    for case in ["static", "edit", "scroll"] {
        let mut times = [Vec::new(), Vec::new(), Vec::new()];
        let mut slots: [[record::Recording; 2]; 3] = Default::default();
        let mut groups: Vec<Arc<Scene>> = Vec::new();
        for i in 0..110 {
            // The input represents already-recorded display lists. Keep fixture
            // construction, full equality checks and device creation outside timing.
            let mut input = Scene::new();
            for j in 0..360 {
                let offset = if case == "scroll" {
                    (i % 18) as f64
                } else {
                    0.
                };
                let tx = Affine::translate((64. * (j % 20) as f64, 40. * (j / 20) as f64 - offset));
                let rect = RoundedRect::new(1., 1., 62., 38., 8.);
                input.push_clip_layer(Fill::NonZero, tx, &rect);
                let changed = case == "edit" && j == 122;
                input.fill(
                    Fill::NonZero,
                    tx,
                    if changed {
                        Color::from_rgb8(i as u8, 80, 90)
                    } else {
                        Color::WHITE
                    },
                    None,
                    &rect,
                );
                if let Cmd::GlyphRun(g) = &mut text {
                    g.transform = tx;
                    g.glyphs[0].x = if changed { (i % 7) as f32 } else { 0. };
                }
                record::replay(&mut input, &text);
                input.pop_layer();
            }
            // Simulate Apace's 32-root groups, replacing one list on edit.
            const CHUNK: usize = 32 * 4;
            for (n, commands) in input.commands.chunks(CHUNK).enumerate() {
                if i == 0 || (case == "edit" && n == 122 / 32) {
                    let mut group = Scene::new();
                    group.commands.extend_from_slice(commands);
                    if i == 0 {
                        groups.push(Arc::new(group));
                    } else {
                        groups[n] = Arc::new(group);
                    }
                }
            }
            let delta = kurbo::Vec2::new(
                0.,
                if case == "scroll" {
                    -((i % 18) as f64)
                } else {
                    0.
                },
            );
            for j in 0..3 {
                let mode = (i + j) % 3;
                let slot = &mut slots[mode][i % 2];
                let start = Instant::now();
                if mode == 0 {
                    slot.scene.reset();
                    for c in &input.commands {
                        record::replay(&mut slot.scene, c);
                    }
                } else {
                    let mut recorder = Recorder::new(std::mem::take(slot), &mut textures, &d);
                    for (group, commands) in groups.iter().zip(input.commands.chunks(CHUNK)) {
                        if mode == 2 && recorder.group(group, delta) {
                            continue;
                        }
                        for c in commands {
                            record::replay(&mut recorder, c);
                        }
                    }
                    *slot = recorder.finish();
                }
                let elapsed = start.elapsed();
                assert!(slot.scene.commands == input.commands);
                if mode == 2 && i >= 2 {
                    assert_eq!(slot.hits, groups.len() - usize::from(case == "edit"));
                    assert_eq!(
                        slot.skipped,
                        input.commands.len() - CHUNK * usize::from(case == "edit")
                    );
                }
                if i >= 10 {
                    times[mode].push(elapsed.as_secs_f64() * 1e6);
                }
            }
        }
        for (mode, samples) in times.iter_mut().enumerate() {
            samples.sort_by(f64::total_cmp);
            eprintln!(
                "record {case} mode={mode} median={:.1} p95={:.1}",
                samples[49], samples[94]
            );
        }
    }
}

#[test]
#[ignore = "requires a GPU adapter"]
fn shared_groups_track_identity_position_reset_and_failure() {
    let d = device();
    let mut engine = Engine::new(&d, 256, 128);
    let target = texture(&d, 256, 128);
    let mut full = Engine::new(&d, 256, 128);
    full.shadow = true;
    let reference = texture(&d, 256, 128);
    let mut source = Arc::new(sample(10., false));
    for i in 0..10 {
        let mut recorder = Recorder::new(engine.take_recording(), &mut engine.textures, &d);
        let mut expected = Scene::new();
        if i == 3 {
            source = Arc::new(sample(55., false));
        }
        if i == 6 {
            recorder.pop_layer();
            recorder.reset();
        }
        if i == 5 {
            for c in &sample(11., false).commands {
                record::replay(&mut expected, c);
                record::replay(&mut recorder, c);
            }
        }
        let hit = recorder.group(&source, kurbo::Vec2::ZERO);
        for cmd in &source.commands {
            record::replay(&mut expected, cmd);
            if !hit {
                record::replay(&mut recorder, cmd);
            }
        }
        assert_eq!(hit, matches!(i, 2 | 9), "frame {i}");
        let recorded = recorder.finish();
        assert_eq!(recorded.scene.commands, expected.commands);
        let p = engine.present(&d, &target, recorded);
        engine.finish(p, i != 6);
        if i == 6 {
            continue;
        }
        assert_eq!(engine.stats.group_hits, usize::from(hit));
        // The second submitted frame can skip comparison even before
        // the spare recording has warmed up. A failed frame resets both.
        let expected_skips = if matches!(i, 1 | 2 | 4 | 8 | 9) {
            source.commands.len()
        } else {
            0
        };
        assert_eq!(
            engine.stats.skipped_comparisons, expected_skips,
            "frame {i}"
        );
        let p = full.present(&d, &reference, expected);
        full.finish(p, true);
        assert!(read(&d, &target) == read(&d, &reference));
    }
}

#[test]
#[ignore = "Release comparison of damage analysis and offscreen presentation with GPU drain"]
fn gpu_group_damage_cost() {
    use std::time::Instant;

    use kurbo::{Rect, Vec2};

    use super::damage::Frame;
    use super::record::{Group, Recording};

    let d = device();
    let surface = Rect::new(0., 0., 1280., 720.);
    let targets = [texture(&d, 1280, 720), texture(&d, 1280, 720)];
    let reference = texture(&d, 1280, 720);
    let mut full = Engine::new(&d, 1280, 720);
    full.shadow = true;
    for case in ["static", "edit", "scroll"] {
        let mut engines = [Engine::new(&d, 1280, 720), Engine::new(&d, 1280, 720)];
        let mut cpu = [Vec::new(), Vec::new()];
        let mut gpu = [Vec::new(), Vec::new()];
        let mut lists: Vec<Arc<Scene>> = Vec::new();
        let mut history: Option<Frame> = None;
        for i in 0..110 {
            let mut scene = Scene::new();
            let (chunk, delta) = if case == "scroll" {
                grid(&mut scene, case, i);
                (32, Vec2::new(0., -((i % 18) as f64)))
            } else {
                clipped_cards(&mut scene, if case == "edit" { i } else { 0 });
                (32 * 5, Vec2::ZERO)
            };
            for (index, commands) in scene.commands.chunks(chunk).enumerate() {
                if i == 0 || (case == "edit" && (index == 122 / 32 || index == 318 / 32)) {
                    let mut source = Scene::new();
                    source.commands.extend_from_slice(commands);
                    if i == 0 {
                        lists.push(Arc::new(source));
                    } else {
                        lists[index] = Arc::new(source);
                    }
                }
            }
            let markers = || {
                lists
                    .iter()
                    .enumerate()
                    .map(|(n, list)| Group::new(n * chunk, list, delta))
                    .collect()
            };
            let mut current = Frame::new(scene.clone(), surface);
            let mut result = None;
            for j in 0..2 {
                let mode = (i + j) % 2;
                let input = Recording {
                    scene: scene.clone(),
                    groups: if mode == 1 { markers() } else { Vec::new() },
                    ..Default::default()
                };
                if let Some(old) = &history {
                    // Isolate comparison from bounds construction. The timed
                    // presentation below includes the real fallback costs.
                    current.groups = if mode == 1 { markers() } else { Vec::new() };
                    let start = Instant::now();
                    let (damage, count) = old
                        .recolor(&current.scene, &current.groups, surface)
                        .unwrap_or_else(|| current.damage_with_stats(Some(old), surface));
                    let elapsed = start.elapsed();
                    if let Some(expected) = &result {
                        assert_eq!(&damage, expected);
                    }
                    result = Some(damage);
                    if i >= 10 {
                        cpu[mode].push(elapsed.as_secs_f64() * 1e6);
                        let skipped = match case {
                            "static" => 1800,
                            "edit" => 1480,
                            _ => 0,
                        };
                        assert_eq!(count, mode * skipped);
                    }
                }
                let start = Instant::now();
                let engine = &mut engines[mode];
                let pending = engine.present(&d, &targets[mode], input);
                engine.finish(pending, true);
                wait(&d);
                if i >= 10 {
                    gpu[mode].push(start.elapsed().as_secs_f64() * 1e6);
                }
            }
            current.groups = markers();
            history = Some(current);
            assert_eq!(
                engines[0].stats.damage_pixels,
                engines[1].stats.damage_pixels
            );
            assert_eq!(engines[0].stats.replayed, engines[1].stats.replayed);
            if matches!(i, 10 | 11 | 109) {
                let pending = full.present(&d, &reference, scene);
                full.finish(pending, true);
                let pixels = read(&d, &reference);
                for target in &targets {
                    assert!(read(&d, target) == pixels, "{case} frame {i}");
                }
            }
        }
        for mode in 0..2 {
            cpu[mode].sort_by(f64::total_cmp);
            gpu[mode].sort_by(f64::total_cmp);
            eprintln!(
                "damage {case} mode={mode} cpu={:.3} p95={:.3} gpu={:.1} p95={:.1} skipped={}",
                cpu[mode][49],
                cpu[mode][94],
                gpu[mode][49],
                gpu[mode][94],
                engines[mode].stats.skipped_comparisons
            );
        }
    }
}

// Independent reference inputs use the same absolute command positions as
// the ordinary scrolling fixture. Only the markers come from the shared lists.
fn scroll_lists(inset: bool) -> Vec<Arc<Scene>> {
    let start = if inset { 3 } else { 1 };
    scrolling((0., 0.), inset).commands[start..start + 28]
        .chunks(7)
        .map(|commands| {
            let mut list = Scene::new();
            list.commands.extend_from_slice(commands);
            Arc::new(list)
        })
        .collect()
}

fn moving_cards(lists: &[Arc<Scene>], shift: (f64, f64), inset: bool) -> record::Recording {
    let start = if inset { 3 } else { 1 };
    record::Recording {
        scene: scrolling(shift, inset),
        groups: lists
            .iter()
            .enumerate()
            .map(|(n, list)| record::Group::new(start + 7 * n, list, shift.into()))
            .collect(),
        ..Default::default()
    }
}

#[test]
fn scroll_scratch_survives_late_rejection_and_reuses_both_buffers() {
    use super::damage::Frame;
    use super::scroll::{Scroll, ScrollScratch};
    let surface = kurbo::Rect::new(0., 0., 256., 128.);
    let mut scratch = ScrollScratch::default();
    let lists = scroll_lists(true);
    let initial = moving_cards(&lists, (0., 0.), true);
    let mut old = Frame::new_reusing(initial.scene, initial.groups, None, surface);
    let first = old.bounds.as_ptr();
    let mut output = None;
    for (step, y) in [-1., -2., -3., -4.].into_iter().enumerate() {
        let mut invalid = moving_cards(&lists, (0., y), true);
        invalid.groups.last_mut().unwrap().delta.y -= 1.;
        let saved = old.bounds.clone();
        assert!(
            Scroll::grouped_with(
                &mut old,
                &invalid.scene,
                &mut invalid.groups,
                surface,
                &mut scratch
            )
            .is_none()
        );
        assert_eq!(old.bounds, saved);
        let mut next = moving_cards(&lists, (0., y), true);
        let reference = Frame::new(next.scene.clone(), surface);
        let (scroll, _) = Scroll::grouped_with(
            &mut old,
            &next.scene,
            &mut next.groups,
            surface,
            &mut scratch,
        )
        .unwrap();
        assert_eq!(old.bounds, reference.bounds);
        assert_eq!(old.bounds.as_ptr() == first, step % 2 == 1);
        let regions = scratch.exposed(scroll.exposed);
        assert_eq!(regions, [scroll.exposed]);
        assert_eq!(*output.get_or_insert(regions.as_ptr()), regions.as_ptr());
        scratch.recycle_output(regions);
        old.scene = next.scene;
        old.groups = next.groups;
    }

    // A rejected repair can leave an exposed strip in scratch. A subsequent
    // scroll in the opposite direction must not include that strip.
    let rows = repair_rows();
    let frame = |y| {
        let input = repair_input(&rows, y);
        Frame::new_reusing(input.scene, input.groups, None, surface)
    };
    let mut prior = frame(24);
    let mut modified = repair_rows();
    modified[0] = rows[0].clone();
    let input = repair_input(&modified, 32);
    let mut rejected = Frame::new_reusing(input.scene, input.groups, None, surface);
    assert!(
        Scroll::repair_with(&mut prior, &mut rejected, surface, &mut scratch, |_, _| 0).is_none()
    );
    let (scroll, _, regions) =
        Scroll::repair_with(&mut prior, &mut frame(16), surface, &mut scratch, |_, _| {
            32768
        })
        .unwrap();
    assert_eq!(regions, [scroll.exposed]);
    assert_eq!(output, Some(regions.as_ptr()));
}

#[test]
fn grouped_scroll_matches_linear_bounds_and_rejects_ambiguous_motion() {
    use kurbo::Rect;

    use super::damage::Frame;
    use super::scroll::Scroll;
    let surface = Rect::new(0., 0., 256., 128.);
    for inset in [true, false] {
        let lists = scroll_lists(inset);
        let initial = moving_cards(&lists, (0., 0.), inset);
        let mut prior = Frame::new(initial.scene, surface);
        prior.groups = initial.groups;
        for y in [-1., -12., -27., 1., 18., 0.] {
            let mut input = moving_cards(&lists, (0., y), inset);
            let mut linear = Frame::new(input.scene.clone(), surface);
            let reference = Scroll::detect(&prior, &mut linear, surface).unwrap();
            let (scroll, n) =
                Scroll::grouped(&mut prior, &input.scene, &mut input.groups, surface).unwrap();
            assert_eq!(n, 4);
            assert_eq!(reference.exposed, scroll.exposed);
            assert_eq!(prior.bounds, linear.bounds);
            prior.scene = input.scene;
            prior.groups = input.groups;
        }
        let original = prior.bounds.clone();
        let cached: Vec<_> = prior
            .groups
            .iter()
            .map(|g| g.scroll_bounds.clone())
            .collect();
        assert!(cached.iter().all(|b| !b.is_empty()));
        for shift in [(1., 0.), (0., 0.5), (0., 80.), (2., 1.), (0., 0.)] {
            let mut input = moving_cards(&lists, shift, inset);
            assert!(
                Scroll::grouped(&mut prior, &input.scene, &mut input.groups, surface).is_none()
            );
        }
        let mut mixed = moving_cards(&lists, (0., -2.), inset);
        let from = if inset { 3 } else { 1 };
        let other = moving_cards(&lists, (0., -3.), inset);
        mixed.scene.commands[from + 7..from + 14]
            .clone_from_slice(&other.scene.commands[from + 7..from + 14]);
        mixed.groups[1] = record::Group::new(from + 7, &lists[1], (0., -3.).into());
        assert!(Scroll::grouped(&mut prior, &mixed.scene, &mut mixed.groups, surface).is_none());
        let mut replaced = moving_cards(&lists, (0., -2.), inset);
        let copy = Arc::new((*lists[0]).clone());
        replaced.groups[0] = record::Group::new(from, &copy, (0., -2.).into());
        assert!(
            Scroll::grouped(&mut prior, &replaced.scene, &mut replaced.groups, surface).is_none()
        );
        let mut overlay = moving_cards(&lists, (0., -2.), inset);
        for s in [&mut prior.scene, &mut overlay.scene] {
            s.fill(
                Fill::NonZero,
                Affine::IDENTITY,
                Color::BLACK,
                None,
                &Rect::new(90., 50., 110., 75.),
            );
        }
        assert_eq!(prior.bounds, original);
        for (group, expected) in prior.groups.iter().zip(cached) {
            assert_eq!(group.scroll_bounds, expected);
        }
        let mut old = Frame::new(prior.scene, surface);
        old.groups = prior.groups;
        assert!(Scroll::grouped(&mut old, &overlay.scene, &mut overlay.groups, surface).is_none());
    }
}

#[test]
#[ignore = "Release comparison of grouped and linear scrolling with GPU drain"]
fn gpu_group_scroll_cost() {
    use std::time::Instant;
    let d = device();
    for inset in [false, true] {
        let (width, height) = if inset { (256, 128) } else { (1280, 720) };
        let mut engines = [
            Engine::new(&d, width, height),
            Engine::new(&d, width, height),
        ];
        engines[0].linear_scroll = true;
        let targets = [texture(&d, width, height), texture(&d, width, height)];
        let mut full = Engine::new(&d, width, height);
        full.shadow = true;
        let reference = texture(&d, width, height);
        let lists = if inset {
            scroll_lists(true)
        } else {
            let mut source = Scene::new();
            grid(&mut source, "scroll", 0);
            source
                .commands
                .chunks(32)
                .map(|commands| {
                    let mut list = Scene::new();
                    list.commands.extend_from_slice(commands);
                    Arc::new(list)
                })
                .collect()
        };
        let mut cpu = [Vec::new(), Vec::new()];
        let mut gpu = [Vec::new(), Vec::new()];
        let mut encode_submit = [Vec::new(), Vec::new()];
        let mut drain = [Vec::new(), Vec::new()];
        for i in 0..110 {
            let y = -((i % 18) as f64);
            let make_input = || {
                if inset {
                    return moving_cards(&lists, (0., y), true);
                }
                let mut scene = Scene::new();
                grid(&mut scene, "scroll", i);
                record::Recording {
                    scene,
                    groups: lists
                        .iter()
                        .enumerate()
                        .map(|(n, list)| record::Group::new(32 * n, list, (0., y).into()))
                        .collect(),
                    ..Default::default()
                }
            };
            for j in 0..2 {
                let mode = (i + j) % 2;
                let input = make_input();
                let e = &mut engines[mode];
                drop(e.take_recording());
                let start = Instant::now();
                let p = e.present(&d, &targets[mode], input);
                e.finish(p, true);
                let submitted = start.elapsed();
                wait(&d);
                let elapsed = start.elapsed();
                if i > 0 {
                    assert_eq!(e.stats.scroll_groups, mode * lists.len());
                    assert_eq!(e.stats.scroll_frames, i as u64);
                }
                if i >= 10 {
                    cpu[mode].push(e.planning_time.as_secs_f64() * 1e6);
                    gpu[mode].push(elapsed.as_secs_f64() * 1e6);
                    encode_submit[mode].push((submitted - e.planning_time).as_secs_f64() * 1e6);
                    drain[mode].push((elapsed - submitted).as_secs_f64() * 1e6);
                }
            }
            let [a, b] = engines.each_ref().map(|e| e.stats);
            assert_eq!(
                (a.damage_pixels, a.replayed, a.history_copy_pixels),
                (b.damage_pixels, b.replayed, b.history_copy_pixels)
            );
            if matches!(i, 1 | 10 | 17 | 18 | 109) {
                let p = full.present(&d, &reference, make_input().scene);
                full.finish(p, true);
                let pixels = read(&d, &reference);
                for t in &targets {
                    assert!(read(&d, t) == pixels, "inset={inset} frame {i}");
                }
            }
        }
        for m in 0..2 {
            cpu[m].sort_by(f64::total_cmp);
            gpu[m].sort_by(f64::total_cmp);
            encode_submit[m].sort_by(f64::total_cmp);
            drain[m].sort_by(f64::total_cmp);
            eprintln!(
                "scroll inset={inset} mode={m} encode_submit_us={:.1} p95={:.1} wait_us={:.1} p95={:.1}",
                encode_submit[m][49], encode_submit[m][94], drain[m][49], drain[m][94]
            );
            eprintln!(
                "scroll inset={inset} mode={m} cpu={:.3} p95={:.3} gpu={:.1} p95={:.1}",
                cpu[m][49], cpu[m][94], gpu[m][49], gpu[m][94]
            );
        }
    }
}

// Rows touching either edge are still in the display list. Exactly on a
// boundary this adds one list, then removes one at the other end.
fn repair_rows() -> Vec<Arc<Scene>> {
    (0..7)
        .map(|row| {
            let mut s = Scene::new();
            for col in 0..8 {
                s.fill(
                    Fill::NonZero,
                    Affine::translate((32. + 24. * col as f64, 16. + 32. * row as f64)),
                    Color::from_rgba8(30 * row, 25 * col, 190, 168),
                    None,
                    &RoundedRect::new(-1., 0., 25., 32., 4.),
                );
            }
            Arc::new(s)
        })
        .collect()
}

fn repair_input(rows: &[Arc<Scene>], y: usize) -> record::Recording {
    let mut input = record::Recording::default();
    let s = &mut input.scene;
    s.fill(
        Fill::NonZero,
        Affine::IDENTITY,
        Color::BLACK,
        None,
        &kurbo::Rect::new(0., 0., 256., 128.),
    );
    s.push_clip_layer(
        Fill::NonZero,
        Affine::IDENTITY,
        &kurbo::Rect::new(32., 16., 224., 112.),
    );
    let delta = kurbo::Vec2::new(0., -(y as f64));
    for (i, row) in rows.iter().enumerate() {
        if i * 32 + 32 < y || i * 32 > y + 96 {
            continue;
        }
        input
            .groups
            .push(record::Group::new(s.commands.len(), row, delta));
        for mut cmd in row.commands.iter().cloned() {
            let anyrender::recording::RenderCommand::Fill(f) = &mut cmd else {
                unreachable!()
            };
            f.transform = f.transform.then_translate(delta);
            s.commands.push(cmd);
        }
    }
    s.pop_layer();
    input
}

#[test]
fn grouped_recolor_repairs_only_translated_fill_and_exposed_strip() {
    use anyrender::recording::RenderCommand as Cmd;

    use super::damage::Frame;
    use super::scroll::{Scroll, ScrollScratch};
    let surface = kurbo::Rect::new(0., 0., 256., 128.);
    let rows = repair_rows();
    let mut changed = rows.clone();
    let Cmd::Fill(f) = &mut Arc::make_mut(&mut changed[2]).commands[3] else {
        panic!()
    };
    f.brush = Color::WHITE.into();
    let input = repair_input(&rows, 16);
    let mut old = Frame::new_reusing(input.scene, input.groups, None, surface);
    let mut scratch = ScrollScratch::default();
    for (lists, y) in [(&changed, 24), (&rows, 16), (&changed, 17)] {
        let mut next = repair_input(lists, y);
        let index = next.groups[2].start + 3;
        let reference = Frame::new(next.scene.clone(), surface);
        for move_fill in [true, false] {
            let mut bad = repair_input(lists, y);
            let Cmd::Fill(f) = &mut bad.scene.commands[index + 1] else {
                panic!()
            };
            if move_fill {
                f.transform = f.transform.then_translate((1., 0.).into());
            } else {
                f.brush = Color::BLACK.into();
            }
            let before = old.bounds.clone();
            assert!(
                Scroll::grouped_with(&mut old, &bad.scene, &mut bad.groups, surface, &mut scratch)
                    .is_none()
            );
            assert_eq!(old.bounds, before);
        }
        let (scroll, matched) = Scroll::grouped_with(
            &mut old,
            &next.scene,
            &mut next.groups,
            surface,
            &mut scratch,
        )
        .unwrap();
        assert_eq!(matched, next.groups.len() - 1);
        assert_eq!(old.bounds, reference.bounds);
        assert_eq!(
            scratch.grouped_regions(scroll),
            [reference.bounds[index].unwrap(), scroll.exposed]
        );
        old.scene = next.scene;
        old.groups = next.groups;
    }
}

#[test]
fn small_scroll_anchors_measure_damage_once_before_accepting_repair() {
    use anyrender::recording::RenderCommand as Cmd;
    use kurbo::Shape;

    use super::damage::Frame;
    use super::scroll::Scroll;
    let surface = kurbo::Rect::new(0., 0., 256., 128.);
    let mut rows = repair_rows();
    for row in &mut rows {
        for cmd in &mut Arc::make_mut(row).commands {
            let Cmd::Fill(f) = cmd else { unreachable!() };
            f.shape = kurbo::Rect::new(0., 0., 1., 1.).to_path(0.1);
            f.transform = Affine::translate((50., 68.));
        }
    }
    let frame = |y| {
        let input = repair_input(&rows, y);
        Frame::new_reusing(input.scene, input.groups, None, surface)
    };
    for pixels in [100, 32_768] {
        let mut calls = 0;
        let result = Scroll::repair(&mut frame(24), &mut frame(32), surface, |_, _| {
            calls += 1;
            pixels
        });
        assert_eq!(calls, 1);
        assert_eq!(result.is_some(), pixels == 32_768);
    }
}

#[test]
fn repair_requires_ordered_motion_and_an_unchanged_clip_and_backdrop() {
    use anyrender::recording::RenderCommand as Cmd;

    use super::damage::Frame;
    use super::scroll::Scroll;
    let surface = kurbo::Rect::new(0., 0., 256., 128.);
    let frame = |input: record::Recording| {
        let mut f = Frame::new(input.scene, surface);
        f.groups = input.groups;
        f
    };
    let rows = repair_rows();
    let mut old = frame(repair_input(&rows, 24));
    let mut repair = |input| {
        Scroll::repair(&mut old, &mut frame(input), surface, |_, _| {
            panic!("unexpected full diff")
        })
    };
    let (_, matched, regions) = repair(repair_input(&rows, 32)).unwrap();
    assert_eq!(matched, 4);
    assert_eq!(regions, [kurbo::Rect::new(32., 104., 224., 112.)]);
    let mut invalid = repair_input(&rows, 32);
    invalid.groups[1].delta.y += 1.;
    assert!(repair(invalid).is_none());
    let mut invalid = repair_input(&rows, 32);
    let Cmd::PushClipLayer(c) = &mut invalid.scene.commands[1] else {
        panic!()
    };
    c.transform = Affine::translate((0., 1.));
    assert!(repair(invalid).is_none());
    let mut invalid = repair_input(&rows, 32);
    let Cmd::Fill(f) = &mut invalid.scene.commands[0] else {
        panic!()
    };
    f.brush = Color::WHITE.into();
    assert!(repair(invalid).is_none());
    let mut invalid = repair_input(&rows, 32);
    invalid.scene.commands.swap(2, 3);
    assert!(repair(invalid).is_none());
    assert!(repair(repair_input(&repair_rows(), 32)).is_none());
    let mut many = repair_rows();
    many[0] = rows[0].clone();
    for row in &mut many[1..] {
        for cmd in &mut Arc::make_mut(row).commands {
            let Cmd::Fill(f) = cmd else { panic!() };
            f.brush = Color::WHITE.into();
        }
    }
    assert!(repair(repair_input(&many, 32)).is_none());
}

#[test]
#[ignore = "requires a GPU adapter"]
fn gpu_scroll_repair_matches_full_across_rows_replacements_and_deletions() {
    use anyrender::recording::RenderCommand as Cmd;
    let d = device();
    let mut local = Engine::new(&d, 256, 128);
    let mut full = Engine::new(&d, 256, 128);
    full.shadow = true;
    let a = texture(&d, 256, 128);
    let b = texture(&d, 256, 128);
    let rows = repair_rows();
    for (mixed, recolor_only) in [(false, false), (true, false), (true, true)] {
        local.invalidate();
        for (i, y) in [16, 24, 32, 40, 48, 56, 64, 72, 64, 56, 48, 40, 32, 24, 16]
            .into_iter()
            .enumerate()
        {
            let mut lists = rows.clone();
            if mixed && i % 2 == 1 {
                let list = Arc::make_mut(&mut lists[2]);
                if !recolor_only && (i == 5 || i == 9) {
                    list.commands.pop();
                } else {
                    let Cmd::Fill(f) = &mut list.commands[3] else {
                        panic!()
                    };
                    f.brush = Color::from_rgba8(220, 30, 45, 137).into();
                    if !recolor_only {
                        f.transform = f.transform.then_translate((7., -3.).into());
                    }
                }
            }
            let input = repair_input(&lists, y);
            let pending = full.present(&d, &b, input.scene.clone());
            full.finish(pending, true);
            let before = local.stats.scroll_frames;
            let pending = local.present(&d, &a, input);
            local.finish(pending, true);
            if i > 0 {
                assert_eq!(
                    local.stats.scroll_frames,
                    before + 1,
                    "mixed {mixed} frame {i} {:?}",
                    local.stats
                );
                assert!(local.stats.scroll_groups > 0);
                if recolor_only && i == 9 {
                    // The padded edit touches the top strip after reversal.
                    assert_eq!(local.stats.regions, 2);
                    assert!(local.stats.damage_pixels < 192 * 16);
                } else if !mixed {
                    assert_eq!(local.stats.damage_pixels, 192 * 8);
                } else {
                    assert!(local.stats.damage_pixels < 192 * 40);
                }
            }
            let left = read(&d, &a);
            let right = read(&d, &b);
            if let Some(j) = left.iter().zip(&right).position(|(x, y)| x != y) {
                panic!(
                    "mixed {mixed} frame {i} pixel {},{} {:?}",
                    j / 4 % 256,
                    j / 4 / 256,
                    local.stats
                );
            }
        }
    }
}

#[test]
#[ignore = "requires a GPU adapter"]
fn gpu_rounded_scroll_bands_match_hybrid_and_fall_back_at_corners() {
    use kurbo::Rect;
    let d = device();
    let mut local = Engine::new(&d, 256, 128);
    let mut full = Engine::new(&d, 256, 128);
    full.shadow = true;
    let a = texture(&d, 256, 128);
    let b = texture(&d, 256, 128);
    for bg in [Color::WHITE, Color::from_rgb8(40, 90, 123)] {
        local.invalidate();
        for y in (0..=64).chain((0..64).rev()) {
            let mut s = Scene::new();
            s.fill(
                Fill::NonZero,
                Affine::IDENTITY,
                bg,
                None,
                &Rect::new(0., 0., 256., 128.),
            );
            for row in 0..6 {
                for col in 0..8 {
                    let tx = Affine::translate((32. * col as f64, 32. * row as f64 - y as f64));
                    let shape = RoundedRect::new(0., 0., 32., 32., 6.);
                    let alpha = [0, 1, 31, 127, 128, 204, 254, 255][col];
                    s.fill(
                        Fill::NonZero,
                        tx,
                        Color::from_rgba8(9, 117, 243, alpha),
                        None,
                        &shape,
                    );
                }
            }
            let p = local.present(&d, &a, s.clone());
            local.finish(p, true);
            let p = full.present(&d, &b, s);
            full.finish(p, true);
            assert!(read(&d, &a) == read(&d, &b), "y={y} bg={bg:?}");
            if (1..64).contains(&y) {
                let band = (7..=25).contains(&(y % 32));
                if band || (y % 32 == 3) {
                    assert_eq!(
                        local.stats.patch_bytes > 0,
                        band && bg == Color::WHITE,
                        "y={y} {:?}",
                        local.stats
                    );
                }
            }
        }
    }
}

#[test]
#[ignore = "requires a GPU adapter"]
fn gpu_opaque_patches_match_hybrid_and_discard_partial_plans() {
    let device = device();
    let mut engine = Engine::new(&device, 256, 128);
    let mut full = Engine::new(&device, 256, 128);
    full.shadow = true;
    let a = texture(&device, 256, 128);
    let b = texture(&device, 256, 128);

    for (i, y) in [16, 24, 32, 40, 48, 56, 64, 72, 64, 56, 48, 40, 32, 24, 16]
        .into_iter()
        .enumerate()
    {
        let mut s = Scene::new();
        s.push_clip_layer(
            Fill::NonZero,
            Affine::IDENTITY,
            &kurbo::Rect::new(12., 8., 244., 120.),
        );
        s.push_clip_layer(
            Fill::NonZero,
            Affine::IDENTITY,
            &kurbo::Rect::new(16., 12., 240., 116.),
        );
        for j in 0..64 {
            s.fill(
                Fill::NonZero,
                Affine::translate((32. * (j % 8) as f64, 18. * (j / 8) as f64 - y as f64)),
                Color::from_rgb8(3 * j, 255 - j, 2 * j),
                None,
                &kurbo::Rect::new(-1., 0., 33., 18.),
            );
        }
        s.pop_layer();
        s.pop_layer();
        let p = full.present(&device, &b, s.clone());
        full.finish(p, true);
        let p = engine.present(&device, &a, s);
        engine.finish(p, true);
        assert_eq!(engine.stats.patch_bytes > 0, i > 0);
        assert!(read(&device, &a) == read(&device, &b), "scroll step {i}");
    }
    engine.invalidate();
    // Two alternating payloads, eviction, then another hit. Compare each
    // result against full Hybrid, including the transfer-only destination.
    for (i, shade) in [0, 1, 2, 1, 2, 3, 1, 3].into_iter().enumerate() {
        let mut scene = Scene::new();
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            Color::from_rgb8(shade * 60, 10, 120),
            None,
            &kurbo::Rect::new(8., 8., 72., 48.),
        );
        let p = full.present(&device, &b, scene.clone());
        full.finish(p, true);
        let p = engine.present_texture(&device, a.texture(), scene.into());
        engine.finish(p, true);
        assert_eq!(engine.stats.patch_bytes > 0, i != 0);
        assert_eq!(
            engine.stats.patch_upload_bytes > 0,
            matches!(i, 1 | 2 | 5 | 6)
        );
        assert!(read(&device, &a) == read(&device, &b), "reuse step {i}");
    }
    engine.invalidate();
    for i in 0..15 {
        let mut s = Scene::new();
        // Exercise a second, distant patch with a nontrivial row pitch.
        for (x, y) in [(1., 1.), (176., 77.)] {
            let c = Color::from_rgb8(i * 17, 111, 223);
            s.fill(
                Fill::NonZero,
                Affine::translate((x, y)),
                c,
                None,
                &kurbo::Rect::new(0., 0., 69., 40.),
            );
        }
        if (3..=6).contains(&i) {
            let tx = Affine::translate((190., 90.));
            let rect = kurbo::Rect::new(0., 0., 16., 16.);
            match i {
                3 => s.fill(
                    Fill::NonZero,
                    tx,
                    Color::from_rgba8(1, 9, 97, 121),
                    None,
                    &rect,
                ),
                4 => s.fill(
                    Fill::NonZero,
                    tx,
                    Color::WHITE,
                    None,
                    &RoundedRect::from_rect(rect, 3.),
                ),
                5 => s.fill(
                    Fill::NonZero,
                    tx.then_translate((0.5, 0.).into()),
                    Color::BLACK,
                    None,
                    &rect,
                ),
                _ => {
                    s.push_clip_layer(Fill::NonZero, tx, &RoundedRect::from_rect(rect, 4.));
                    s.fill(Fill::NonZero, tx, Color::BLACK, None, &rect);
                    s.pop_layer();
                }
            }
        }
        let p = full.present(&device, &b, s.clone());
        full.finish(p, true);
        let p = engine.present(&device, &a, s);
        engine.finish(p, i != 11);
        if i != 11 {
            assert_eq!(
                engine.stats.patch_bytes > 0,
                matches!(i, 1 | 2 | 8..=10 | 13 | 14),
                "step {i} {:?}",
                engine.stats
            );
            assert!(read(&device, &a) == read(&device, &b), "edit step {i}");
        }
    }
}

#[test]
#[ignore = "requires a GPU adapter"]
fn gpu_patch_probe_reuploads_overwritten_bytes_and_recovers_alternation() {
    let d = device();
    let mut engine = Engine::new(&d, 256, 128);
    let mut full = Engine::new(&d, 256, 128);
    full.shadow = true;
    let a = texture(&d, 256, 128);
    let b = texture(&d, 256, 128);
    // Frame zero initializes history. Upload 32 is overwritten during bypass.
    // Probe its old bytes first, then verify both slots hit on alternation.
    for (i, shade) in (0..=64).chain([32, 65, 32, 65]).enumerate() {
        let mut scene = Scene::new();
        scene.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            Color::from_rgb8(shade, 10, 120),
            None,
            &kurbo::Rect::new(8., 8., 72., 48.),
        );
        let p = engine.present_texture(&d, a.texture(), scene.clone().into());
        engine.finish(p, true);
        assert_eq!(engine.stats.patch_bytes > 0, i > 0);
        assert_eq!(
            engine.stats.patch_upload_bytes > 0,
            (1..=66).contains(&i),
            "frame {i}"
        );
        if i > 64 {
            let p = full.present(&d, &b, scene);
            full.finish(p, true);
            assert!(read(&d, &a) == read(&d, &b), "probe frame {i}");
        }
    }
}

#[test]
#[ignore = "requires a GPU adapter"]
fn gpu_patch_upload_follows_scroll_copy_and_rejects_oversize_damage() {
    use anyrender::recording::RenderCommand as Cmd;
    use kurbo::Shape;
    let d = device();
    let mut engine = Engine::new(&d, 256, 128);
    let mut full = Engine::new(&d, 256, 128);
    full.shadow = true;
    let a = texture(&d, 256, 128);
    let b = texture(&d, 256, 128);
    let mut rows = repair_rows();
    for (i, row) in rows.iter_mut().enumerate() {
        for (j, cmd) in Arc::make_mut(row).commands.iter_mut().enumerate() {
            let Cmd::Fill(f) = cmd else { unreachable!() };
            f.shape = kurbo::Rect::new(0., 0., 24., 32.).to_path(0.1);
            f.brush = Color::from_rgb8(32 * i as u8, 31 * j as u8, 0).into();
        }
    }
    for (i, y) in [16, 24, 32, 40, 48, 40, 32, 24, 16].into_iter().enumerate() {
        let mut lists = rows.clone();
        if i % 2 == 1 {
            let Cmd::Fill(f) = &mut Arc::make_mut(&mut lists[2]).commands[3] else {
                unreachable!()
            };
            f.brush = Color::WHITE.into();
        }
        let input = repair_input(&lists, y);
        let p = full.present(&d, &b, input.scene.clone());
        full.finish(p, true);
        let p = engine.present(&d, &a, input);
        engine.finish(p, true);
        if i > 0 {
            assert_eq!(engine.stats.regions, 2);
            assert_eq!(engine.stats.scroll_frames, i as u64);
            assert!(engine.stats.patch_bytes > 0);
        }
        assert!(read(&d, &a) == read(&d, &b), "mixed frame {i}");
    }
    for c in [Color::BLACK, Color::WHITE] {
        let mut s = Scene::new();
        s.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            c,
            None,
            &kurbo::Rect::new(0., 0., 256., 66.),
        );
        let p = engine.present(&d, &a, s);
        engine.finish(p, true);
    }
    assert_eq!(engine.stats.regions, 1);
    assert_eq!(engine.stats.patch_bytes, 0);
}

#[test]
#[ignore = "requires a GPU adapter"]
fn gpu_partial_fractional_curves_and_gradients_match_full_hybrid() {
    let d = device();
    let mut local = Engine::new(&d, 1280, 720);
    let mut full = Engine::new(&d, 1280, 720);
    full.shadow = true;
    let a = texture(&d, 1280, 720);
    let b = texture(&d, 1280, 720);
    for step in 0..8 {
        let mut s = Scene::new();
        s.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            Color::from_rgb8(245, 248, 252),
            None,
            &kurbo::Rect::new(0., 0., 1280., 720.),
        );
        for k in 0..6 {
            let x = 180.0 * k as f64 + 70.3 + if k == 5 { step as f64 * 0.37 } else { 0. };
            let y = 105.0 * k as f64 + 81.3 + if k == 5 { step as f64 * 0.29 } else { 0. };
            let grad = peniko::Gradient::new_linear((0.2, 0.4), (58.7, 35.1)).with_stops([
                Color::from_rgba8(210, 55, 90, 185),
                Color::from_rgba8(40, 130, 220, 175),
            ]);
            s.push_clip_layer(
                Fill::NonZero,
                Affine::translate((180.0 * k as f64 + 66., 105.0 * k as f64 + 77.)),
                &kurbo::Rect::new(0., 0., 72., 48.),
            );
            s.fill(
                Fill::NonZero,
                Affine::translate((x, y)),
                &grad,
                None,
                &RoundedRect::new(0.15, 0.35, 57.85, 34.65, 9.7),
            );
            s.stroke(
                &kurbo::Stroke::new(1.35),
                Affine::translate((x, y)),
                Color::from_rgba8(20, 30, 45, 200),
                None,
                &RoundedRect::new(1.1, 1.3, 56.9, 33.7, 8.4),
            );
            s.pop_layer();
        }
        let p = full.present(&d, &b, s.clone());
        full.finish(p, true);
        let p = local.present(&d, &a, s);
        local.finish(p, true);
        if step > 0 {
            assert_eq!(local.stats.partial_frames, step as u64);
        }
        let left = read(&d, &a);
        let right = read(&d, &b);
        if let Some(j) = left.iter().zip(&right).position(|(x, y)| x != y) {
            panic!(
                "step {step} pixel {},{} differs {} vs {} {:?}",
                j / 4 % 1280,
                j / 4 / 1280,
                left[j],
                right[j],
                local.stats
            );
        }
    }
}

#[test]
#[ignore = "requires a GPU adapter"]
fn gpu_disjoint_partial_passes_restore_nested_clip_and_translucent_edges() {
    use kurbo::{BezPath, Rect, Shape};
    let d = device();
    let mut local = Engine::new(&d, 256, 128);
    let mut full = Engine::new(&d, 256, 128);
    full.shadow = true;
    let a = texture(&d, 256, 128);
    let b = texture(&d, 256, 128);
    for step in 0..6 {
        let mut scene = Scene::new();
        for x in [10., 152.] {
            let tx = Affine::translate((x, 24.));
            scene.push_clip_layer(Fill::NonZero, tx, &Rect::new(0., 0., 90., 70.));
            let mut ring = BezPath::new();
            for r in [Rect::new(0., 0., 88., 68.), Rect::new(22., 20., 48., 52.)] {
                ring.extend(r.path_elements(0.1));
            }
            scene.push_clip_layer(Fill::EvenOdd, tx, &ring);
            scene.fill(
                Fill::NonZero,
                tx,
                Color::from_rgba8(80, 50, 210, 155),
                None,
                &Rect::new(0., 0., 88., 68.),
            );
            scene.fill(
                Fill::EvenOdd,
                tx.then_translate((step as f64 * 3., 0.).into()),
                Color::from_rgba8(180, 120, 60, 166),
                None,
                &RoundedRect::new(-2.25, 3.25, 58.75, 65.5, 5.5),
            );
            scene.pop_layer();
            scene.pop_layer();
        }
        let p = full.present(&d, &b, scene.clone());
        full.finish(p, true);
        let p = local.present(&d, &a, scene);
        local.finish(p, true);
        if step > 0 {
            assert_eq!(local.stats.regions, 2);
            assert_eq!(local.stats.patch_bytes, 0);
            assert_eq!(local.stats.partial_frames, step as u64);
        }
        assert!(read(&d, &a) == read(&d, &b), "nested clips at step {step}");
    }
}

#[test]
fn clipped_group_scroll_updates_spans_preserves_rejections_and_repairs_boundaries() {
    use kurbo::{Rect, Vec2};

    use super::damage::Frame;
    use super::record::{Group, LocalBound, Recording};
    use super::scroll::{Scroll, ScrollScratch};

    let surface = Rect::new(0., 0., 256., 128.);
    let rows: Vec<Arc<Scene>> = (0..6)
        .map(|row| {
            let mut s = Scene::new();
            for col in 0..2 {
                let tx = Affine::translate((32. + 96. * col as f64, 16. + 28. * row as f64));
                let clip = RoundedRect::new(0., 0., 88., 24., 5.);
                s.push_clip_layer(Fill::NonZero, tx, &clip);
                s.push_clip_layer(Fill::EvenOdd, tx, &Rect::new(2., 1., 85., 23.));
                s.fill(
                    Fill::NonZero,
                    tx,
                    Color::from_rgba8(40 * row, 70 * col, 180, 190),
                    None,
                    &Rect::new(0., 0., 88., 24.),
                );
                s.pop_layer();
                s.pop_layer();
            }
            Arc::new(s)
        })
        .collect();

    let build = |lists: &[Arc<Scene>], y: i32, include_groups: bool| {
        let mut rec = Recording::default();
        let s = &mut rec.scene;
        s.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            Color::WHITE,
            None,
            &surface,
        );
        // Sub-surface solid backdrop on the scroll container itself (painted before PushClipLayer).
        s.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            Color::from_rgb8(240, 244, 248),
            None,
            &Rect::new(24., 16., 232., 104.),
        );
        s.push_clip_layer(
            Fill::NonZero,
            Affine::IDENTITY,
            &Rect::new(24., 16., 232., 104.),
        );
        let delta = Vec2::new(0., f64::from(-y));
        for (i, row) in lists.iter().enumerate() {
            let top = 16 + 28 * i as i32 - y;
            if top + 24 < 16 || top > 104 {
                continue;
            }
            if include_groups {
                rec.groups.push(Group::new(s.commands.len(), row, delta));
            }
            for cmd in &row.commands {
                match cmd {
                    anyrender::recording::RenderCommand::PushClipLayer(c) => {
                        s.push_clip_layer(c.fill, c.transform.then_translate(delta), &c.clip);
                    }
                    anyrender::recording::RenderCommand::Fill(f) => {
                        s.fill(
                            f.fill,
                            f.transform.then_translate(delta),
                            &f.brush,
                            f.brush_transform,
                            &f.shape,
                        );
                    }
                    anyrender::recording::RenderCommand::PopLayer => s.pop_layer(),
                    _ => unreachable!(),
                }
            }
        }
        s.pop_layer();
        rec
    };

    let mut scratch = ScrollScratch::default();
    let init = build(&rows, 0, true);
    let mut prior = Frame::new_reusing(init.scene, init.groups, None, surface);
    for y in [1, 4, 3] {
        let mut bad = build(&rows, y, true);
        bad.groups.last_mut().unwrap().delta.y -= 1.;
        let saved_bounds = prior.bounds.clone();
        let saved_spans = prior.spans.clone();
        assert!(
            Scroll::grouped_with(
                &mut prior,
                &bad.scene,
                &mut bad.groups,
                surface,
                &mut scratch
            )
            .is_none()
        );
        assert_eq!(prior.bounds, saved_bounds);
        assert_eq!(prior.spans, saved_spans);

        let mut next = build(&rows, y, true);
        let fresh = Frame::new(next.scene.clone(), surface);
        let reused = Frame::new_reusing(
            next.scene.clone(),
            next.groups
                .iter()
                .map(|g| Group::new(g.start, &g.source.upgrade().unwrap(), g.delta))
                .collect(),
            Some(&prior),
            surface,
        );
        assert_eq!(reused.bounds, fresh.bounds);
        assert_eq!(reused.spans, fresh.spans);

        let (scroll, moved) = Scroll::grouped_with(
            &mut prior,
            &next.scene,
            &mut next.groups,
            surface,
            &mut scratch,
        )
        .unwrap();
        assert!(moved >= 3);
        assert!(scroll.exposed.height() >= 1.);
        assert_eq!(prior.bounds, fresh.bounds);
        assert_eq!(prior.spans, fresh.spans);
        prior.scene = next.scene;
        prior.groups = next.groups;
    }

    // Corrupt a cached Pop into Fill to exercise mid-group clip-span rollback.
    let mut corrupted = Frame::new_reusing(prior.scene.clone(), Vec::new(), None, surface);
    let mut g = Group::new(prior.groups[0].start, &rows[0], prior.groups[0].delta);
    // Preserve the length and corrupt the last pop after one complete
    // sibling span and one open span. A short cache bypasses replay entirely.
    g.scroll_bounds = prior.groups[0].scroll_bounds.clone();
    assert_eq!(g.scroll_bounds.len(), g.end - g.start);
    let last = g.scroll_bounds.last_mut().unwrap();
    assert_eq!(*last, LocalBound::Pop);
    *last = LocalBound::Fill(Rect::new(0., 0., 88., 24.));
    corrupted.groups.push(g);
    let check = build(&rows, 3, true);
    let recovered =
        Frame::new_reusing(check.scene.clone(), check.groups, Some(&corrupted), surface);
    let reference = Frame::new(check.scene, surface);
    assert!(recovered.reusable);
    assert_eq!(recovered.bounds, reference.bounds);
    assert_eq!(recovered.spans, reference.spans);

    // Boundary crossing with groups (Scroll::repair_with) and without groups
    // (detect_or_repair_with).
    for grouped in [true, false] {
        let first = build(&rows, 20, grouped);
        let mut old = Frame::new_reusing(first.scene, first.groups, None, surface);
        for y in [24, 28, 32, 28, 24, 20] {
            let next = build(&rows, y, grouped);
            let mut cur = Frame::new_reusing(next.scene, next.groups, Some(&old), surface);
            if grouped {
                let (_, matched, regions) =
                    Scroll::repair_with(&mut old, &mut cur, surface, &mut scratch, |a, b| {
                        b.damage_with_stats(Some(a), surface).0.pixels(surface)
                    })
                    .unwrap();
                assert!(matched >= 2);
                assert!(!regions.is_empty());
            } else {
                let dmg = cur.damage_with_stats(Some(&old), surface).0.pixels(surface);
                let (_, regions) =
                    Scroll::detect_or_repair_with(&old, &mut cur, surface, dmg, &mut scratch)
                        .unwrap();
                assert!(!regions.is_empty());
            }
            old = cur;
        }
    }

    // Reject a partial backdrop behind the port and any full-port overlay painted on top.
    let mut partial_bg_a = build(&rows, 0, false).scene;
    let mut partial_bg_b = build(&rows, 4, false).scene;
    for s in [&mut partial_bg_a, &mut partial_bg_b] {
        s.commands[1] = {
            let mut tmp = Scene::new();
            tmp.fill(
                Fill::NonZero,
                Affine::IDENTITY,
                Color::BLACK,
                None,
                &Rect::new(24., 16., 120., 104.),
            );
            tmp.commands.pop().unwrap()
        };
    }
    assert!(
        Scroll::detect_or_repair_with(
            &Frame::new(partial_bg_a, surface),
            &mut Frame::new(partial_bg_b, surface),
            surface,
            32768,
            &mut scratch,
        )
        .is_none()
    );
    let mut top_overlay_a = build(&rows, 0, false).scene;
    let mut top_overlay_b = build(&rows, 4, false).scene;
    for s in [&mut top_overlay_a, &mut top_overlay_b] {
        s.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            Color::from_rgba8(0, 0, 0, 80),
            None,
            &Rect::new(24., 16., 232., 104.),
        );
    }
    assert!(
        Scroll::detect_or_repair_with(
            &Frame::new(top_overlay_a, surface),
            &mut Frame::new(top_overlay_b, surface),
            surface,
            32768,
            &mut scratch,
        )
        .is_none()
    );
}

#[test]
#[ignore = "requires a GPU adapter and system fonts"]
fn gpu_clipped_document_text_scroll_reuses_every_boundary_and_edit() {
    use glory_render::Action;
    use glory_ui::{text, view};
    let app = super::super::WindowApp::new();
    let renderer = app.renderer();
    renderer.set_viewport(256, 128, 1.).unwrap();
    renderer.set_css(
        "html{background:white} body{margin:8px;background:#f4f7fa} \
         .port{width:192px;height:80px;background:#eef3f8;overflow:auto} \
         .row{width:174px;height:24px;background:#dee;margin-bottom:2px;overflow:hidden;border-radius:4px}",
    );
    let port_ref = app.app().scope().cage(None);
    let edited_ref = app.app().scope().cage(None);
    let row = |name: &'static str| view().class("row").fill(text().content(name));
    app.mount(
        view().class("port").node_ref(port_ref).fill((
            row("First"),
            row("Second"),
            view()
                .class("row")
                .node_ref(edited_ref)
                .fill(text().content("Third")),
            row("Fourth"),
            row("Fifth"),
            row("Sixth"),
        )),
    )
    .unwrap();
    let d = device();
    let mut local = Engine::new(&d, 256, 128);
    let mut full = Engine::new(&d, 256, 128);
    full.shadow = true;
    let a = texture(&d, 256, 128);
    let b = texture(&d, 256, 128);

    // Step across y = 0..=30..=0 so rows enter and leave at y = 23<->24 and 24<->25,
    // including a simultaneous paint_background update while crossing a boundary.
    let steps: Vec<i32> = (0..=30).chain((0..30).rev()).collect();
    for (idx, y) in steps.into_iter().enumerate() {
        app.app()
            .scope()
            .action(Action::ScrollTo {
                node: port_ref.get().unwrap(),
                x: 0.,
                y: f64::from(y),
            })
            .unwrap();
        app.app().flush().unwrap();
        if idx == 25 {
            renderer
                .set_paint_background(
                    edited_ref.get().unwrap(),
                    Some(glory_render::style::Color(240, 210, 190, 255)),
                )
                .unwrap();
        }
        let mut recorder = Recorder::new(local.take_recording(), &mut local.textures, &d);
        renderer.paint(&mut recorder);
        let recorded = recorder.finish();
        let p = local.present(&d, &a, recorded);
        local.finish(p, true);
        if idx > 0 {
            assert_eq!(
                local.stats.scroll_frames, idx as u64,
                "missed scroll reuse at step {idx} (y={y}): {:?}",
                local.stats
            );
        }
        if idx < 6 || (22..=28).contains(&idx) || (34..=40).contains(&idx) || idx == 59 {
            let mut scene = Scene::new();
            renderer.paint(&mut scene);
            let p = full.present(&d, &b, scene);
            full.finish(p, true);
            assert!(
                read(&d, &a) == read(&d, &b),
                "pixel mismatch at step {idx} (y={y}): {:?}",
                local.stats
            );
        }
    }
    assert_eq!(local.stats.scroll_frames, 60);
    assert_eq!(local.stats.full_frames, 1);

    // Exercise port height divisible by row pitch (80 / 20 == 4), where a top
    // row leaves on the exact same frame a bottom row enters.
    renderer.set_css(
        "html{background:white} body{margin:8px;background:#f4f7fa} \
         .port{width:192px;height:80px;background:#eef3f8;overflow:auto} \
         .row{width:174px;height:18px;background:#dee;margin-bottom:2px;overflow:hidden;border-radius:4px}",
    );
    local.invalidate();
    let base_scrolls = local.stats.scroll_frames;
    let base_full = local.stats.full_frames;
    let aligned_steps: Vec<i32> = (0..=10)
        .map(|k| k * 4)
        .chain((0..10).rev().map(|k| k * 4))
        .collect();
    for (idx, y) in aligned_steps.into_iter().enumerate() {
        app.app()
            .scope()
            .action(Action::ScrollTo {
                node: port_ref.get().unwrap(),
                x: 0.,
                y: f64::from(y),
            })
            .unwrap();
        app.app().flush().unwrap();
        let mut recorder = Recorder::new(local.take_recording(), &mut local.textures, &d);
        renderer.paint(&mut recorder);
        let recorded = recorder.finish();
        let p = local.present(&d, &a, recorded);
        local.finish(p, true);
        let mut scene = Scene::new();
        renderer.paint(&mut scene);
        let p = full.present(&d, &b, scene);
        full.finish(p, true);
        assert!(
            read(&d, &a) == read(&d, &b),
            "aligned pitch mismatch at step {idx} (y={y}): {:?}",
            local.stats
        );
    }
    assert_eq!(local.stats.scroll_frames - base_scrolls, 20);
    assert_eq!(local.stats.full_frames - base_full, 1);
}

#[test]
fn rounded_box_classifies_straight_bands_corner_cutouts_and_rejects_irregular_paths() {
    use kurbo::{BezPath, Point, Rect, RoundedRect, Shape};

    use super::scroll::{RoundedClip, rounded_box};

    // Plain rectangle has no CurveTo and is handled by local_rectangle instead.
    assert!(rounded_box(&Rect::new(0., 0., 64., 40.).to_path(0.1)).is_none());

    // Uniform RoundedRect (starts on top straight edge with ClosePath).
    let rr = RoundedRect::new(0., 0., 64., 40., 14.).to_path(0.1);
    let parsed = rounded_box(&rr).expect("recognize RoundedRect");
    let tx = Affine::translate((64., 40.));
    // Disjoint outside outer box (e.g. adjacent row seam expanded by MARGIN=2).
    assert_eq!(
        parsed.classify(tx, Rect::new(0., 80., 1280., 81.)),
        Some(RoundedClip::Empty)
    );
    // 2x2 diagonal corner overlap lies strictly outside the r=14 arc convex hull.
    for corner_clip in [
        Rect::new(64., 40., 66., 42.),
        Rect::new(126., 40., 128., 42.),
        Rect::new(126., 78., 128., 80.),
        Rect::new(64., 78., 66., 80.),
    ] {
        assert_eq!(parsed.classify(tx, corner_clip), Some(RoundedClip::Empty));
    }
    // Middle vertical straight band [y0+14 .. y1-14] reduces to an exact FullRect.
    assert_eq!(
        parsed.classify(tx, Rect::new(0., 56., 1280., 57.)),
        Some(RoundedClip::FullRect(Rect::new(64., 56., 128., 57.)))
    );
    // Middle horizontal straight band [x0+14 .. x1-14] reduces to an exact FullRect.
    assert_eq!(
        parsed.classify(tx, Rect::new(80., 40., 110., 80.)),
        Some(RoundedClip::FullRect(Rect::new(80., 40., 110., 80.)))
    );
    // Corner-overlapping clip stays Curved.
    assert_eq!(
        parsed.classify(tx, Rect::new(64., 40., 78., 54.)),
        Some(RoundedClip::Curved)
    );
    // Fractional placement never reduces to integer FullRect.
    assert_eq!(
        parsed.classify(
            Affine::translate((64.5, 40.)),
            Rect::new(0., 56., 1280., 57.)
        ),
        Some(RoundedClip::Curved)
    );

    // Apace CssBox-style path: starts at MoveTo(0, r) with TL arc first and no ClosePath,
    // plus mixed sharp bottom corners (top-rounded tab).
    let mut tab = BezPath::new();
    for (idx, el) in kurbo::Arc::new(
        Point::new(10., 10.),
        kurbo::Vec2::new(10., 10.),
        std::f64::consts::PI,
        std::f64::consts::FRAC_PI_2,
        0.,
    )
    .path_elements(0.1)
    .enumerate()
    {
        assert!(idx > 0 || matches!(el, kurbo::PathEl::MoveTo(_)));
        tab.push(el);
    }
    for el in kurbo::Arc::new(
        Point::new(54., 10.),
        kurbo::Vec2::new(10., 10.),
        1.5 * std::f64::consts::PI,
        std::f64::consts::FRAC_PI_2,
        0.,
    )
    .path_elements(0.1)
    {
        match el {
            kurbo::PathEl::MoveTo(p) => tab.line_to(p),
            other => tab.push(other),
        }
    }
    tab.line_to((64., 40.));
    tab.line_to((0., 40.));
    let parsed_tab = rounded_box(&tab).expect("recognize CssBox top-rounded tab");
    // Bottom band [30..40] has sharp corners so the entire bottom strip reduces to FullRect!
    assert_eq!(
        parsed_tab.classify(Affine::IDENTITY, Rect::new(0., 38., 64., 40.)),
        Some(RoundedClip::FullRect(Rect::new(0., 38., 64., 40.)))
    );

    // Each arc is monotone, but the opposite corners cross. The center
    // has nonzero winding even though it lies in both midpoint cutouts.
    let mut crossing = BezPath::new();
    crossing.move_to((0., 90.));
    crossing.curve_to((90., 90.), (90., 90.), (90., 0.));
    crossing.line_to((100., 0.));
    crossing.line_to((100., 10.));
    crossing.curve_to((10., 10.), (10., 10.), (10., 100.));
    crossing.line_to((0., 100.));
    crossing.close_path();
    assert_ne!(crossing.winding(Point::new(50., 50.)), 0);
    assert!(rounded_box(&crossing).is_none());

    // Reject concave notch, anticlockwise contour, and multi-contour ring with hole.
    let mut notched = tab.clone();
    notched.line_to((12., 20.));
    assert!(rounded_box(&notched).is_none());

    let mut hole = rr.clone();
    hole.move_to((16., 16.));
    hole.line_to((16., 24.));
    hole.line_to((48., 24.));
    hole.line_to((48., 16.));
    hole.close_path();
    assert!(rounded_box(&hole).is_none());
}

#[test]
#[ignore = "requires a GPU adapter and system fonts"]
fn gpu_ring_scroll_wraps_thousands_of_frames_switches_ports_and_recovers() {
    use glory_render::Action;
    use glory_ui::{text, view};

    let d = device();

    // Part 1: 2,048 continuous scroll frames across >25 full ring wrap revolutions
    // on an inset scrollport with fixed Header + fixed Footer, direction reversals,
    // non-row-aligned steps, translucent rounded cards, nested clips, and color edits.
    let mut local = Engine::new(&d, 256, 128);
    let mut full = Engine::new(&d, 256, 128);
    full.shadow = true;
    let a = texture(&d, 256, 128);
    let b = texture(&d, 256, 128);

    let build_scene = |scroll_y: i32, frame_idx: usize, count: usize| {
        let mut s = Scene::new();
        // Fixed backdrop, header (0..16), and footer (108..128).
        s.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            Color::from_rgb8(242, 246, 250),
            None,
            &kurbo::Rect::new(0., 0., 256., 128.),
        );
        s.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            Color::from_rgb8(28, 36, 52),
            None,
            &kurbo::Rect::new(0., 0., 256., 16.),
        );
        s.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            Color::from_rgb8(42, 52, 68),
            None,
            &kurbo::Rect::new(0., 108., 256., 128.),
        );
        // Inset scrollport [12, 16, 244, 108] (height = 92px).
        let port = kurbo::Rect::new(12., 16., 244., 108.);
        s.push_clip_layer(Fill::NonZero, Affine::IDENTITY, &port);
        s.fill(
            Fill::NonZero,
            Affine::IDENTITY,
            Color::from_rgb8(230, 238, 246),
            None,
            &port,
        );
        // Virtualize visible rows in a tall 40,000px list so y can scroll thousands of pixels.
        let first_row = ((scroll_y - 40).max(0) / 26) as usize;
        let last_row = (((scroll_y + 120) / 26) as usize + 1).min(count);
        for row in first_row..last_row {
            let y = 18. + (row as i32 * 26 - scroll_y) as f64;
            for col in 0..4usize {
                let idx = row * 4 + col;
                let x = 16. + col as f64 * 56.;
                let card = kurbo::Rect::new(0., 0., 52., 22.);
                let hot = frame_idx.is_multiple_of(37) && row == first_row + 1 && col == 2;
                let color = if hot {
                    Color::from_rgba8(230, 64, 88, 210)
                } else {
                    Color::from_rgba8(
                        (50 + (idx * 37) % 160) as u8,
                        (70 + (idx * 53) % 140) as u8,
                        (110 + (idx * 29) % 130) as u8,
                        196,
                    )
                };
                s.push_clip_layer(
                    Fill::NonZero,
                    Affine::translate((x, y)),
                    &RoundedRect::new(0., 0., 52., 22., 6.),
                );
                s.fill(
                    Fill::NonZero,
                    Affine::translate((x, y)),
                    color,
                    None,
                    &RoundedRect::new(0., 0., 52., 22., 6.),
                );
                s.fill(
                    Fill::NonZero,
                    Affine::translate((x + 6., y + 6.)),
                    Color::from_rgba8(255, 255, 255, 180),
                    None,
                    &card.inset(-16.),
                );
                s.pop_layer();
            }
        }
        s.pop_layer();
        s
    };

    let mut y = 0i32;
    let mut row_count = 1600usize;
    let deltas = [1, 1, 1, 7, 13, 1, -3, 5, 11, -7, 1, 8, 1, -1, 3, 9];
    for frame_idx in 0..2048usize {
        if frame_idx > 0 {
            let step = deltas[frame_idx % deltas.len()];
            y = (y + step).clamp(0, 32_000);
            if y == 32_000 || y == 0 {
                y = 240;
            }
        }
        // Delete trailing virtual row while scrolling mid-stream.
        if frame_idx == 512 {
            row_count -= 1;
        }
        let scene = build_scene(y, frame_idx, row_count);
        let prev_scrolls = local.stats.scroll_frames;
        let pending = local.present(&d, &a, scene.clone());
        // Inject a failed presentation mid-wrap and verify full clean recovery.
        if frame_idx == 1024 {
            local.finish(pending, false);
            let retry = local.present(&d, &a, scene.clone());
            local.finish(retry, true);
            assert_eq!(local.stats.damage_pixels, 256 * 128);
        } else {
            local.finish(pending, true);
            if local.stats.scroll_frames > prev_scrolls {
                assert_eq!(
                    local.stats.history_copy_pixels, 0,
                    "ring scroll should avoid history copy at frame {frame_idx}"
                );
            }
        }
        // Verify 0-LSB pixel parity across multiple wrap seams, edits, reversals, and recovery.
        {
            let ref_pending = full.present(&d, &b, scene);
            full.finish(ref_pending, true);
            let actual = read(&d, &a);
            let expected = read(&d, &b);
            if let Some(i) = actual.iter().zip(&expected).position(|(a, b)| a != b) {
                panic!(
                    "ring wrap mismatch at frame {frame_idx} (y={y}) pixel ({}, {}) channel {}: {} vs {} {:?}",
                    i / 4 % 256,
                    i / 4 / 256,
                    i % 4,
                    actual[i],
                    expected[i],
                    local.stats
                );
            }
        }
    }
    assert!(local.stats.scroll_frames > 1950);

    // Part 2: Dynamic resize mid-wrap + two independent document text scrollports alternating.
    local.resize(&d, 320, 140);
    full.resize(&d, 320, 140);
    let a2 = texture(&d, 320, 140);
    let b2 = texture(&d, 320, 140);
    let app = super::super::WindowApp::new();
    let renderer = app.renderer();
    renderer.set_viewport(320, 140, 1.).unwrap();
    renderer.set_css(
        "html,body{margin:0;padding:0;background:white} \
         .wrap{display:flex;flex-direction:row;width:320px;height:140px} \
         .port{width:152px;height:120px;margin:4px;background:#eef3f8;overflow:auto;scrollbar-width:none} \
         .item{width:140px;height:22px;margin:2px;background:#cde0f5;border-radius:5px}",
    );
    let scope = app.app().scope();
    let left_port = scope.cage(None);
    let right_port = scope.cage(None);
    let make_items = |prefix: &'static str| {
        (
            view().class("item").fill(text().content(prefix)),
            view().class("item").fill(text().content("Row B")),
            view().class("item").fill(text().content("Row C")),
            view().class("item").fill(text().content("Row D")),
            view().class("item").fill(text().content("Row E")),
            view().class("item").fill(text().content("Row F")),
            view().class("item").fill(text().content("Row G")),
            view().class("item").fill(text().content("Row H")),
        )
    };
    app.mount(
        view().class("wrap").fill((
            view()
                .class("port")
                .node_ref(left_port)
                .fill(make_items("Left A")),
            view()
                .class("port")
                .node_ref(right_port)
                .fill(make_items("Right A")),
        )),
    )
    .unwrap();

    let mut ly = 0.0;
    let mut ry = 0.0;
    let mut port_switch_unwraps = 0usize;
    for step in 0..18usize {
        if step > 0 {
            // Scroll left port for 4 steps, then right port for 4 steps, then back to left port.
            if (1..=4).contains(&step) || (9..=13).contains(&step) {
                ly += if step.is_multiple_of(3) { 5.0 } else { 2.0 };
                scope
                    .action(Action::ScrollTo {
                        node: left_port.get().unwrap(),
                        x: 0.,
                        y: ly,
                    })
                    .unwrap();
            } else {
                ry += if step.is_multiple_of(2) { 4.0 } else { 3.0 };
                scope
                    .action(Action::ScrollTo {
                        node: right_port.get().unwrap(),
                        x: 0.,
                        y: ry,
                    })
                    .unwrap();
            }
            app.app().flush().unwrap();
        }
        let mut recorder = Recorder::new(local.take_recording(), &mut local.textures, &d);
        renderer.paint(&mut recorder);
        let recorded = recorder.finish();
        let p = local.present(&d, &a2, recorded);
        local.finish(p, true);
        if local.stats.history_copy_pixels == 320 * 140 {
            port_switch_unwraps += 1;
        } else if step > 0 {
            assert_eq!(local.stats.history_copy_pixels, 0, "step {step}");
        }
        let mut scene = Scene::new();
        renderer.paint(&mut scene);
        let p = full.present(&d, &b2, scene);
        full.finish(p, true);
        assert!(
            read(&d, &a2) == read(&d, &b2),
            "dual scrollport mismatch at step {step} (ly={ly}, ry={ry}): {:?}",
            local.stats
        );
    }
    assert!(port_switch_unwraps >= 2);
}
