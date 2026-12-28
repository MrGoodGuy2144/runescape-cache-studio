//! Compares pictures of the graphics card with those of the processor, without a window, and
//! measures both: `CACHE FOLDER [ground=MATERIAL] [sky=MODEL] OUTFIT|item=ID|object=ID...`
#[cfg(not(target_os = "linux"))]
fn main() {}
#[cfg(target_os = "linux")]
fn main() -> anyhow::Result<()> {
    use anyhow::anyhow;
    use eframe::glow::{self, HasContext};
    use glutin::api::egl::{device::Device, display::Display};
    use glutin::config::{ConfigSurfaceTypes, ConfigTemplateBuilder};
    use glutin::context::{ContextApi, ContextAttributesBuilder, GlProfile, Version};
    use glutin::prelude::*;
    use rsct::{anim::Rest, backdrop::*, cache::*, gpu::*, image2d::Img, outfit::*, particles::Cloud, raster::Camera, source::open_dir};
    use std::{sync::Arc, time::Instant};
    let es = std::env::var_os("ES").is_some();
    let want = std::env::var("CARD").unwrap_or_default();
    let mut found = None;
    for d in Device::query_devices()? {
        let Ok(display) = (unsafe { Display::with_device(&d, None) }) else { continue };
        let Ok(mut configs) = (unsafe { display.find_configs(ConfigTemplateBuilder::new().with_surface_type(ConfigSurfaceTypes::empty()).build()) }) else { continue };
        let Some(c) = configs.next() else { continue };
        let api = if es { ContextApi::Gles(Some(Version::new(3, 0))) } else { ContextApi::OpenGl(Some(Version::new(3, 3))) };
        let a = ContextAttributesBuilder::new().with_context_api(api).with_profile(GlProfile::Core).build(None);
        let Ok(x) = (unsafe { display.create_context(&c, &a) }) else { continue };
        let Ok(x) = x.make_current_surfaceless() else { continue };
        let gl = unsafe { glow::Context::from_loader_function_cstr(|s| display.get_proc_address(s)) };
        let name = unsafe { gl.get_parameter_string(glow::RENDERER) };
        if name.contains(&want) {
            println!("{name}, {:?}, good enough: {}", gl.version(), Gpu::new(&gl).is_some());
            found = Some((gl, x));
            break;
        }
    }
    let (gl, _keep) = found.ok_or_else(|| anyhow!("no graphics card"))?;
    let a: Vec<String> = std::env::args().skip(1).collect();
    let c = Cache::new(open_dir(a[0].as_ref())?, None);
    let w = Wardrobe::load(&c)?;
    let mut around = Backdrop::default();
    let g = Gpu::default();
    let (cw, ch) = (1400usize, 1200usize);
    let fbo = unsafe {
        let t = gl.create_texture().map_err(|e| anyhow!(e))?;
        gl.bind_texture(glow::TEXTURE_2D, Some(t));
        gl.tex_image_2d(glow::TEXTURE_2D, 0, glow::RGBA8 as i32, cw as i32, ch as i32, 0, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelUnpackData::Slice(None));
        let f = gl.create_framebuffer().map_err(|e| anyhow!(e))?;
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(f));
        gl.framebuffer_texture_2d(glow::FRAMEBUFFER, glow::COLOR_ATTACHMENT0, glow::TEXTURE_2D, Some(t), 0);
        f
    };
    for name in &a[2..] {
        let (kind, id) = name.split_once('=').map_or(("", 0), |(k, i)| (k, i.parse().unwrap_or(0)));
        let (s, an) = match kind {
            "ground" => {
                let all = grounds(&c)?;
                around.floor = Some(Arc::new(Floor::ground(&c, all.iter().find(|g| g.material == id).ok_or_else(|| anyhow!("no ground"))?)?));
                around.grid = true;
                continue;
            }
            "sky" => {
                around.sky = Some(Arc::new(Sky::dome(&c, id, 512)?));
                continue;
            }
            "" => {
                let mut l = Look::default();
                w.put_on(&mut l, w.presets.iter().find(|p| p.name == *name).ok_or_else(|| anyhow!("no outfit {name}"))?);
                (scene(&c, &w, &l, 1024)?.0, Some(c.animation(movements(&c, &w, &l)[0].1)?))
            }
            k => (c.scene(c.config_model(if k == "item" { Kind::Item } else { Kind::Object }, id)?, 1024), None),
        };
        let s = Arc::new(s);
        let r = Rest::new(&s.model);
        let cloud = Cloud::new(&s, an.as_ref().map(|a| (a as &dyn rsct::anim::Motion, &r)));
        for zoom in [1.0, 3.0] {
            let cam = Camera { zoom, ..Default::default() };
            let (mut prepare, mut card, mut last) = (vec![], vec![], None);
            for i in 0..30 {
                let t = 0.5 + i as f32 * 0.05;
                let begin = Instant::now();
                let d = cloud.at(t, [0.0; 2]);
                let p = an.as_ref().map(|a| a.pose(&s.model, &r, t));
                let f = Arc::new(Frame::new(s.clone(), [cw, ch], cam, 4, p.as_deref(), &d, around.clone()));
                prepare.push(begin.elapsed().as_secs_f32() * 1000.0);
                let begin = Instant::now();
                unsafe {
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
                    gl.clear_color(0.0, 0.0, 0.0, 0.0);
                    gl.clear(glow::COLOR_BUFFER_BIT);
                    g.try_paint(&gl, &f, [0, 0, cw as i32, ch as i32])?;
                    gl.finish();
                }
                card.push(begin.elapsed().as_secs_f32() * 1000.0);
                last = Some((d, p));
            }
            let (d, p) = last.ok_or_else(|| anyhow!("nothing"))?;
            let mut one = Img::new(cw, ch);
            unsafe { gl.read_pixels(0, 0, cw as i32, ch as i32, glow::RGBA, glow::UNSIGNED_BYTE, glow::PixelPackData::Slice(Some(&mut one.px))) };
            let begin = Instant::now();
            let mut two = s.render_posed(cw, ch, &cam, 2, p.as_deref(), &d);
            around.paint(&mut two, &s, &cam);
            let slow = begin.elapsed().as_secs_f32() * 1000.0;
            // Side by side on a dark background, the processor's to the right.
            let mut both = Img::new(cw * 2, ch);
            let (mut sum, mut far) = (0f64, 0usize);
            for y in 0..ch {
                for x in 0..cw {
                    let (i, k) = (((ch - 1 - y) * cw + x) * 4, (y * cw + x) * 4);
                    let mut worst = 0.0f32;
                    for c in 0..3 {
                        let q = one.px[i + c] as f32 + 30.0 * (1.0 - one.px[i + 3] as f32 / 255.0);
                        let a = two.px[k + 3] as f32 / 255.0;
                        let v = two.px[k + c] as f32 * a + 30.0 * (1.0 - a);
                        both.px[(y * cw * 2 + x) * 4 + c] = q.min(255.0) as u8;
                        both.px[(y * cw * 2 + cw + x) * 4 + c] = v.min(255.0) as u8;
                        worst = worst.max((q - v).abs());
                    }
                    sum += worst as f64;
                    far += (worst > 24.0) as usize;
                    both.px[(y * cw * 2 + x) * 4 + 3] = 255;
                    both.px[(y * cw * 2 + cw + x) * 4 + 3] = 255;
                }
            }
            let first = card[0];
            [&mut prepare, &mut card].into_iter().for_each(|v| v.sort_by(f32::total_cmp));
            println!("{name}, zoom {zoom}, {} particles: prepare {:.1} ms, card {:.1} (slowest {:.1}, first {first:.0}), processor {slow:.0}; mean difference {:.2}, {:.2}% far off", d.len(), prepare[15], card[15], card[28], sum / (cw * ch) as f64, far as f64 * 100.0 / (cw * ch) as f64);
            std::fs::write(std::path::Path::new(&a[1]).join(format!("{}-{zoom}.png", name.replace([' ', ':', '='], "_"))), both.png()?)?;
        }
    }
    Ok(())
}
