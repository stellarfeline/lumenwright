//! The library entry point, `lumenwright::render`: it draws what the CLI draws,
//! refuses a missing jar by name before reading anything, and gives the same
//! CPU pixels for any thread count. Tests that draw need the vanilla client jar
//! (found like the CLI does, or via LUMENWRIGHT_MC_JAR) and skip without it.

use std::path::{Path, PathBuf};
use std::process::Command;

use lumenwright::glam::{DVec3, Vec3};
use lumenwright::render::sky;
use lumenwright::render::{BackendKind, Mode};
use lumenwright::scene::camera::Camera;
use lumenwright::world::{Dimension, Entity};
use lumenwright::{
    ChunkRect, EntityPolicy, HqOptions, HqSkyModel, QuickOptions, QuickSkyColours, Rendered,
    Request, RequestError, Sky, SkyLook, StatedSky, StatedTick, WorldSource,
};
use lumenwright_cli::fixture;
use lumenwright_cli::jar;
use lumenwright_cli::unifont;

fn client_jar() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("LUMENWRIGHT_MC_JAR") {
        return Some(PathBuf::from(p));
    }
    jar::resolve_jar(&jar::JarRequest {
        explicit: None,
        version: Some(fixture::VERSION_NAME),
        allow_download: false,
    })
    .ok()
}

/// The Unifont directory (LUMENWRIGHT_UNIFONT, or the cache's), if there is one.
fn client_unifont() -> Option<&'static Path> {
    static DIR: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        if let Ok(p) = std::env::var("LUMENWRIGHT_UNIFONT") {
            return Some(PathBuf::from(p));
        }
        unifont::resolve_unifont(&unifont::UnifontRequest {
            explicit: None,
            version: Some(fixture::VERSION_NAME),
            allow_download: false,
        })
        .ok()
    })
    .as_deref()
}

macro_rules! require_jar {
    () => {
        match client_jar() {
            Some(j) => j,
            None => {
                eprintln!(
                    "skipping: no Minecraft {} client jar available",
                    fixture::VERSION_NAME
                );
                return;
            }
        }
    };
}

fn tmp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("lumenwright-lib-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The block-entity gallery, looked at from the north side as the CLI tests do.
const EYE: [f64; 3] = [9.5, 70.5, 11.5];
const TARGET: [f64; 3] = [9.5, 65.4, -2.0];
const RADIUS: i32 = 8;

fn camera() -> Camera {
    let pos = DVec3::from_array(EYE);
    let (yaw, pitch) = Camera::look_at(pos, DVec3::from_array(TARGET));
    Camera {
        pos,
        yaw,
        pitch,
        fov_y: 60.0,
    }
}

fn request<'a>(world: &'a Path, jar: &'a Path, mode: Mode) -> Request<'a> {
    let cam = camera();
    Request {
        stage: Default::default(),
        sky_biome: None,
        world: WorldSource::Dir {
            path: world,
            dimension: Dimension::Overworld,
        },
        chunks: ChunkRect::around(cam.pos, RADIUS),
        jar,
        unifont: client_unifont(),
        resource_packs: &[],
        camera: cam,
        mode,
        backend: BackendKind::Cpu,
        width: 192,
        height: 108,
        entities: EntityPolicy::default(),
        quick: QuickOptions {
            ssaa: 2,
            draw_distance: (RADIUS * 16) as f32,
            ..QuickOptions::default()
        },
        hq: HqOptions {
            spp: 8,
            ..HqOptions::default()
        },
        sky: Sky::Vanilla {
            time: None,
            sun_dir: Some(sky::sun_direction(40.0, 135.0)),
            hq: HqSkyModel {
                render_distance: (RADIUS * 16) as f32,
                ..HqSkyModel::default()
            },
        },
    }
}

fn cli_png(world: &Path, jar: &Path, mode: &str, out: &Path) -> image::RgbaImage {
    let status = Command::new(env!("CARGO_BIN_EXE_lumenwright"))
        .args(["--log", "warn", "render", "--offline", "--backend", "cpu"])
        .arg("--world")
        .arg(world)
        .arg("--minecraft-jar")
        .arg(jar)
        .arg("--unifont")
        .arg(client_unifont().expect("the unifont: set LUMENWRIGHT_UNIFONT or run `lumenwright assets fetch-unifont 1.21.11`"))
        .arg("--output")
        .arg(out)
        .args(["--mode", mode, "--width", "192", "--height", "108"])
        .args(["--camera", &format!("{},{},{}", EYE[0], EYE[1], EYE[2])])
        .args([
            "--look-at",
            &format!("{},{},{}", TARGET[0], TARGET[1], TARGET[2]),
        ])
        .args(["--fov", "60", "--render-distance", &RADIUS.to_string()])
        .args(["--ssaa", "2", "--spp", "8", "--sun-altitude", "40"])
        .status()
        .unwrap();
    assert!(status.success());
    image::open(out).unwrap().to_rgba8()
}

#[test]
fn cli_png_equals_library_pixels() {
    let jar = require_jar!();
    let dir = tmp("cli-vs-lib");
    let world = dir.join("world");
    fixture::block_entity_gallery().write(&world).unwrap();
    for (name, mode) in [("quick", Mode::Quick), ("hq", Mode::Hq)] {
        let png = cli_png(&world, &jar, name, &dir.join(format!("{name}.png")));
        let lib = lumenwright::render(&request(&world, &jar, mode)).unwrap();
        assert_eq!((png.width(), png.height()), (lib.width, lib.height));
        assert_eq!(lib.rgba.len(), 192 * 108 * 4);
        assert!(
            png.as_raw() == &lib.rgba,
            "{name}: the CLI's PNG and the library's pixels differ"
        );
        assert!(lib.backend.starts_with("cpu"), "{}", lib.backend);
        assert_eq!(lib.backend_fallback, None);
        assert_eq!(lib.hdr.is_some(), mode == Mode::Hq);
        assert!(lib.chunks_loaded > 0);
        assert!(
            lib.block_entity_stats.rendered.values().sum::<usize>() > 0,
            "{name}: no block entity drawn"
        );
    }
}

#[test]
fn a_missing_jar_is_refused_by_name_before_anything_is_read() {
    // Neither the world nor the jar exists: the jar is named, so nothing was opened first.
    let world = Path::new("/nonexistent/lumenwright/world");
    let jar = Path::new("/nonexistent/lumenwright/client.jar");
    let err = match lumenwright::render(&request(world, jar, Mode::Quick)) {
        Ok(_) => panic!("rendered without a jar"),
        Err(e) => e,
    };
    assert_eq!(
        err.downcast_ref::<RequestError>(),
        Some(&RequestError::JarNotFound(jar.to_path_buf())),
        "{err:#}"
    );
}

#[test]
fn a_stated_sky_is_drawn_as_given() {
    let jar = require_jar!();
    let dir = tmp("stated-sky");
    let world = dir.join("world");
    fixture::block_entity_gallery().write(&world).unwrap();
    let mut req = request(&world, &jar, Mode::Quick);
    // Look straight up: the frame is all sky.
    req.camera.pitch = -90.0;
    req.sky = Sky::Stated(lumenwright::StatedSky::new(
        lumenwright::QuickSkyColours {
            sky: Vec3::new(1.0, 0.0, 0.0),
            fog: Vec3::new(1.0, 0.0, 0.0),
            sun_dir: Vec3::new(0.0, -1.0, 0.0),
            sky_factor: 1.0,
        },
        sky::hq_sky(Vec3::Y, 1.5, 1.0),
    ));
    let out = lumenwright::render(&req).unwrap();
    let red = out
        .rgba
        .chunks(4)
        .filter(|p| p[0] == 255 && p[1] == 0 && p[2] == 0)
        .count();
    assert_eq!(red, 192 * 108, "the stated sky colour fills the frame");
}

/// A stated sky standing at a tick is drawn as `Sky::Vanilla` at that `time` is, when the
/// caller states the colours and suns Lumenwright derives there
/// (`QuickSkyColours::vanilla`, `sky::hq_sky`): byte for byte on the CPU, in quick mode
/// (the sunrise glow, the moon and the stars of the tick) and in HQ mode under the game's
/// look and under the look by time of day (its weight, the sky light and the lens's sky).
/// The tick moves the frame: without it the same stated sky draws something else.
#[test]
fn a_stated_sky_at_a_tick_is_the_vanilla_sky_at_it() {
    let jar = require_jar!();
    let dir = tmp("stated-tick");
    let world = dir.join("world");
    fixture::block_entity_gallery().write(&world).unwrap();
    let store = lumenwright::assets::load_resources(&jar, None, &[]).unwrap();
    let distance = (RADIUS * 16) as f32;
    let forward = camera().basis().0;
    // 12800: the sun just set, the glow up; 18000: midnight, the moon and the stars out.
    for (time, mode, look) in [
        (12800, Mode::Quick, SkyLook::ByTime),
        (18000, Mode::Quick, SkyLook::ByTime),
        (12800, Mode::Hq, SkyLook::Game),
        (12800, Mode::Hq, SkyLook::ByTime),
        (18000, Mode::Hq, SkyLook::Game),
    ] {
        let env = lumenwright::assets::environment::sample(
            &store,
            "minecraft:overworld",
            "minecraft:plains",
            time,
        )
        .expect("a 1.21.11 jar carries environment attributes");
        let sun = sky::celestial_direction(env.sun_angle);
        let mut vanilla = request(&world, &jar, mode);
        vanilla.sky = Sky::Vanilla {
            time: Some(time),
            sun_dir: Some(sun),
            hq: HqSkyModel {
                look,
                render_distance: distance,
                ..HqSkyModel::default()
            },
        };
        let colours = QuickSkyColours::vanilla(
            Some(&env),
            "minecraft:plains",
            time,
            Some(sun),
            forward,
            distance,
        );
        let untimed = StatedSky::new(colours, sky::hq_sky(sun, sky::DEFAULT_SUN_INTENSITY, 1.0));
        let mut tick = StatedTick::new(time, look);
        tick.render_distance = distance;
        let mut stated = vanilla;
        stated.sky = Sky::Stated(untimed.at(tick));
        let mut bare = vanilla;
        bare.sky = Sky::Stated(untimed);
        let name = format!("{mode:?} {look:?} at {time}");
        let want = lumenwright::render(&vanilla).unwrap().rgba;
        let got = lumenwright::render(&stated).unwrap().rgba;
        let differing = want
            .chunks(4)
            .zip(got.chunks(4))
            .filter(|(a, b)| a != b)
            .count();
        assert_eq!(differing, 0, "{name}: pixels differ from Sky::Vanilla's");
        assert_ne!(
            lumenwright::render(&bare).unwrap().rgba,
            want,
            "{name}: the tick moved nothing"
        );
    }
}

/// A JSON file from the client jar.
fn jar_json(jar: &Path, name: &str) -> serde_json::Value {
    let f = std::fs::File::open(jar).unwrap();
    let mut z = zip::ZipArchive::new(f).unwrap();
    let mut e = z.by_name(name).unwrap();
    let mut s = String::new();
    std::io::Read::read_to_string(&mut e, &mut s).unwrap();
    serde_json::from_str(&s).unwrap()
}

fn hex_rgb(v: &serde_json::Value) -> [i32; 3] {
    let n = i32::from_str_radix(v.as_str().unwrap().trim_start_matches('#'), 16).unwrap();
    [(n >> 16) & 0xFF, (n >> 8) & 0xFF, n & 0xFF]
}

/// A linear colour track of `day.json` at `ticks`, read straight from its
/// keyframes: the two around `ticks` (wrapping over the 24000-tick period),
/// each channel `a + floor(f * (b - a))` as the client's `ARGB.srgbLerp`.
fn day_track(day: &serde_json::Value, track: &str, ticks: i64) -> [i32; 3] {
    let keys: Vec<(i64, [i32; 3])> = day["tracks"][track]["keyframes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| (k["ticks"].as_i64().unwrap(), hex_rgb(&k["value"])))
        .collect();
    let t = ticks.rem_euclid(24000);
    let i = keys.iter().rposition(|k| k.0 <= t);
    let (a, b) = match i {
        Some(i) if i + 1 < keys.len() => (keys[i], keys[i + 1]),
        Some(i) => (keys[i], (keys[0].0 + 24000, keys[0].1)),
        None => (
            (keys[keys.len() - 1].0 - 24000, keys[keys.len() - 1].1),
            keys[0],
        ),
    };
    let f = (t - a.0) as f32 / (b.0 - a.0) as f32;
    [0, 1, 2].map(|c| a.1[c] + (f * (b.1[c] - a.1[c]) as f32).floor() as i32)
}

#[test]
fn quick_sky_follows_the_vanilla_day() {
    let jar = require_jar!();
    let dir = tmp("vanilla-sky");
    let world = dir.join("world");
    fixture::block_entity_gallery().write(&world).unwrap();
    let day = jar_json(&jar, "data/minecraft/timeline/day.json");
    let plains = jar_json(&jar, "data/minecraft/worldgen/biome/plains.json");
    let overworld = jar_json(&jar, "data/minecraft/dimension_type/overworld.json");
    let base_sky = hex_rgb(&plains["attributes"]["minecraft:visual/sky_color"]);
    let base_fog = hex_rgb(&overworld["attributes"]["minecraft:visual/fog_color"]);
    let mul = |a: [i32; 3], b: [i32; 3]| [0, 1, 2].map(|c| a[c] * b[c] / 255);
    // Looking north, 60° up: no sunrise tint (the camera faces neither the east
    // nor the west), the sun and moon 30° off the view at noon and midnight.
    // Along that ray the sky disc (height 16, rim 512) is hit at radius
    // 16 / tan 60°, so its fog is the vertex distances 16 and 512.25 mixed by
    // radius / 512, over FogSkyEnd = 128 (8 chunks).
    let s = 16.0 / 60f32.to_radians().tan() / 512.0;
    let disc_fog = (16.0 * (1.0 - s) + 512.249_94 * s) / 128.0;
    // The fog colour leans to the sky by 1 - lerp(min(512 / 16, 8) / 32, 0.25, 1)^0.25.
    let lean = 1.0 - (0.25f32 + 0.75 * 0.25).powf(0.25);
    for (name, ticks) in [("noon", 6000), ("dusk", 12500), ("midnight", 18000)] {
        let sky = mul(
            base_sky,
            day_track(&day, "minecraft:visual/sky_color", ticks),
        );
        let fog0 = mul(
            base_fog,
            day_track(&day, "minecraft:visual/fog_color", ticks),
        );
        let fog = [0, 1, 2].map(|c| fog0[c] + (lean * (sky[c] - fog0[c]) as f32).floor() as i32);
        let want = [0, 1, 2].map(|c| sky[c] as f32 + (fog[c] - sky[c]) as f32 * disc_fog);
        let mut req = request(&world, &jar, Mode::Quick);
        req.camera.yaw = 180.0;
        req.camera.pitch = -60.0;
        req.sky = Sky::Vanilla {
            time: Some(ticks),
            sun_dir: None,
            hq: HqSkyModel {
                sun_intensity: 1.5,
                ..HqSkyModel::CHUNKY
            },
        };
        let out = lumenwright::render(&req).unwrap();
        // The median of the centre 5×5 pixels (a star may sit on one).
        let (w, h) = (out.width as usize, out.height as usize);
        let got = [0, 1, 2].map(|c| {
            let mut v: Vec<u8> = (0..25)
                .map(|i| out.rgba[((h / 2 - 2 + i / 5) * w + w / 2 - 2 + i % 5) * 4 + c])
                .collect();
            v.sort();
            v[12]
        });
        eprintln!(
            "{name} ({ticks}): sky #{:02x}{:02x}{:02x}, fog #{:02x}{:02x}{:02x}; zenith-side pixel {got:?}, vanilla {want:.1?}",
            sky[0], sky[1], sky[2], fog[0], fog[1], fog[2]
        );
        for c in 0..3 {
            assert!(
                (got[c] as f32 - want[c]).abs() <= 2.0,
                "{name}: channel {c} is {} where the vanilla sky gives {:.1}",
                got[c],
                want[c]
            );
        }
    }
}

fn on_threads(n: usize, req: &Request) -> Rendered {
    rayon::ThreadPoolBuilder::new()
        .num_threads(n)
        .build()
        .unwrap()
        .install(|| lumenwright::render(req).unwrap())
}

#[test]
fn cpu_pixels_are_identical_across_thread_counts() {
    let jar = require_jar!();
    let dir = tmp("threads");
    let world = dir.join("world");
    fixture::showcase().write(&world).unwrap();
    let items = dir.join("items");
    fixture::item_gallery(true).write(&items).unwrap();
    // The item gallery's view (fixture::ITEM_GALLERY_VIEW).
    let item_eye = DVec3::new(7.5, 67.6, 9.5);
    let (yaw, pitch) = Camera::look_at(item_eye, DVec3::new(7.5, 66.0, 2.5));
    let views = [
        (
            &world,
            Camera {
                // The showcase's own player view (fixture::showcase).
                pos: DVec3::new(18.5, 72.0 + 1.62, 22.5),
                yaw: 150.0,
                pitch: 18.0,
                fov_y: 70.0,
            },
        ),
        (
            &items,
            Camera {
                pos: item_eye,
                yaw,
                pitch,
                fov_y: 60.0,
            },
        ),
    ];
    for ((world, camera), mode) in views.iter().flat_map(|v| [(v, Mode::Quick), (v, Mode::Hq)]) {
        let mut req = request(world, &jar, mode);
        req.camera = *camera;
        req.chunks = ChunkRect::around(req.camera.pos, RADIUS);
        let one = on_threads(1, &req);
        if world == &&items {
            assert!(
                one.entity_stats.items_rendered.values().sum::<usize>() > 0,
                "no item drawn"
            );
        }
        assert!(one.backend.contains("1 thread"), "{}", one.backend);
        for n in [3, 8] {
            let many = on_threads(n, &req);
            assert!(
                many.backend.contains(&format!("{n} threads")),
                "{}",
                many.backend
            );
            assert!(
                one.rgba == many.rgba,
                "{mode:?}: pixels differ between 1 and {n} threads"
            );
            assert_eq!(
                one.hdr.as_ref().map(|h| h
                    .iter()
                    .flatten()
                    .map(|f| f.to_bits())
                    .collect::<Vec<_>>()),
                many.hdr.as_ref().map(|h| h
                    .iter()
                    .flatten()
                    .map(|f| f.to_bits())
                    .collect::<Vec<_>>()),
                "{mode:?}: radiance differs between 1 and {n} threads"
            );
        }
    }
}

/// A stone floor at y 64 with a bed on it, seen from the south.
fn stage_floor(dir: &Path) -> PathBuf {
    let mut w = fixture::FixtureWorld::new();
    let block = |name: &str, props: &[(&str, &str)]| lumenwright::world::BlockState {
        name: format!("minecraft:{name}"),
        properties: props
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    };
    for x in -12..=12 {
        for z in -12..=12 {
            w.set(x, 63, z, block("stone", &[]));
        }
    }
    for (z, part) in [(-3, "foot"), (-4, "head")] {
        w.set(
            4,
            64,
            z,
            block(
                "red_bed",
                &[("facing", "north"), ("part", part), ("occupied", "false")],
            ),
        );
        w.block_entity([4, 64, z], "bed", vec![]);
    }
    w.entity("pig", [-4.0, 64.0, -3.0], 0.0, vec![]);
    let world = dir.join("world");
    w.write(&world).unwrap();
    world
}

fn staged(id: &str, pos: [f64; 3], extra: Vec<(&str, fastnbt::Value)>) -> Entity {
    let list = |v: &[f64]| fastnbt::Value::List(v.iter().map(|&d| d.into()).collect());
    let mut c: std::collections::HashMap<String, fastnbt::Value> =
        extra.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
    c.insert("id".into(), fastnbt::Value::String(id.into()));
    c.insert("Pos".into(), list(&pos));
    Entity::from_nbt(&c.into_iter().collect()).unwrap()
}

fn stage_request<'a>(world: &'a Path, jar: &'a Path, mode: Mode) -> Request<'a> {
    let mut req = request(world, jar, mode);
    req.camera = Camera {
        pos: DVec3::new(0.0, 66.0, 6.0),
        yaw: 180.0,
        pitch: 12.0,
        fov_y: 60.0,
    };
    req.chunks = ChunkRect::around(req.camera.pos, RADIUS);
    req
}

/// Pixels that differ between two frames, as (left, middle, right) thirds.
fn thirds(a: &lumenwright::Rendered, b: &lumenwright::Rendered) -> [usize; 3] {
    let mut n = [0; 3];
    for (i, (p, q)) in a.rgba.chunks(4).zip(b.rgba.chunks(4)).enumerate() {
        if p != q {
            n[(i % a.width as usize) * 3 / a.width as usize] += 1;
        }
    }
    n
}

#[test]
fn a_stage_places_a_body_and_leaves_one_out() {
    let jar = require_jar!();
    let dir = tmp("stage");
    let world = stage_floor(&dir);
    let plain = lumenwright::render(&stage_request(&world, &jar, Mode::Quick)).unwrap();
    assert_eq!(plain.block_entity_stats.rendered.get("bed"), Some(&2));
    assert_eq!(plain.entity_stats.rendered.get("pig"), Some(&1));

    let hidden = |e: &Entity| e.short_id() == "pig";
    let mut req = stage_request(&world, &jar, Mode::Quick);
    req.stage.hidden = Some(&hidden);
    let without = lumenwright::render(&req).unwrap();
    assert_eq!(without.entity_stats.rendered.get("pig"), None);
    let [l, m, r] = thirds(&plain, &without);
    assert!(
        l > 50 && m == 0 && r == 0,
        "the pig alone went: {l} {m} {r}"
    );

    let mut bodies = [staged("minecraft:zombie", [0.0, 64.0, -3.0], vec![])];
    let mut req = stage_request(&world, &jar, Mode::Quick);
    req.stage.bodies = &bodies;
    let stood = lumenwright::render(&req).unwrap();
    assert_eq!(stood.entities_loaded, plain.entities_loaded + 1);
    let [l, m, r] = thirds(&plain, &stood);
    assert!(
        l == 0 && m > 100 && r == 0,
        "the zombie alone came: {l} {m} {r}"
    );
    // The moment it is caught in moves its pixels and nobody else's.
    bodies[0].posture.aggressive = true;
    let mut req = stage_request(&world, &jar, Mode::Quick);
    req.stage.bodies = &bodies;
    let raised = lumenwright::render(&req).unwrap();
    let [l, m, r] = thirds(&stood, &raised);
    assert!(
        l == 0 && m > 10 && r == 0,
        "its arms alone rose: {l} {m} {r}"
    );
    // The save was not written.
    let again = lumenwright::render(&stage_request(&world, &jar, Mode::Quick)).unwrap();
    assert!(plain.rgba == again.rgba);
}

/// A displayed lantern is an emitter in HQ mode: at midnight the floor by it is brighter
/// than by a displayed stone of the same size.
#[test]
fn a_displayed_lantern_lights_the_floor_at_night() {
    let jar = require_jar!();
    let dir = tmp("displayed-lantern");
    let world = stage_floor(&dir);
    let floor = |name: &str| {
        let state = fastnbt::Value::Compound(
            [(
                "Name".to_string(),
                fastnbt::Value::String(format!("minecraft:{name}")),
            )]
            .into(),
        );
        let bodies = [staged(
            "minecraft:block_display",
            [-0.5, 64.0, 0.0],
            vec![("block_state", state)],
        )];
        let mut req = stage_request(&world, &jar, Mode::Hq);
        req.stage.bodies = &bodies;
        req.hq.spp = 64;
        req.sky = Sky::Vanilla {
            time: Some(18000),
            sun_dir: None,
            hq: HqSkyModel::default(),
        };
        let f = lumenwright::render(&req).unwrap();
        // The bottom rows: floor in front of the block.
        let hdr = f.hdr.unwrap();
        let row = f.width as usize * (f.height as usize - 12);
        hdr[row..].iter().map(|p| p[0] + p[1] + p[2]).sum::<f32>()
    };
    let (lit, dark) = (floor("lantern"), floor("stone"));
    assert!(lit > dark * 2.0, "lantern {lit}, stone {dark}");
}

/// The mean colour of a rectangle of a frame, 0..255.
fn mean(f: &lumenwright::Rendered, x: std::ops::Range<u32>, y: std::ops::Range<u32>) -> [f32; 3] {
    let mut sum = [0.0; 3];
    let n = (x.len() * y.len()) as f32;
    for j in y {
        for i in x.clone() {
            let p = ((j * f.width + i) * 4) as usize;
            for (s, v) in sum.iter_mut().zip(&f.rgba[p..p + 3]) {
                *s += *v as f32 / n;
            }
        }
    }
    sum
}

/// A frame's sky and fog are those of the biome the request names: here a data pack's red
/// sky, with fog that ends at eight blocks.
#[test]
fn a_named_biome_gives_the_frame_its_sky_and_its_fog() {
    let jar = require_jar!();
    let dir = tmp("sky-biome");
    let world = stage_floor(&dir);
    let biome = dir.join("pack/data/demo/worldgen/biome");
    std::fs::create_dir_all(&biome).unwrap();
    std::fs::write(
        biome.join("red.json"),
        r##"{"attributes": {"minecraft:visual/sky_color": "#ff0000",
            "minecraft:visual/fog_color": "#ff0000",
            "minecraft:visual/fog_start_distance": 0.0,
            "minecraft:visual/fog_end_distance": 8.0}}"##,
    )
    .unwrap();
    let packs = [dir.join("pack")];
    let draw = |biome: Option<&str>, fog: bool| {
        let mut req = stage_request(&world, &jar, Mode::Hq);
        req.resource_packs = &packs;
        req.sky_biome = biome;
        req.hq.fog = fog;
        req.sky = Sky::Vanilla {
            time: Some(6000),
            sun_dir: None,
            hq: HqSkyModel::GAME,
        };
        lumenwright::render(&req).unwrap()
    };
    let (own, red) = (draw(None, false), draw(Some("demo:red"), false));
    let fogged = draw(Some("demo:red"), true);
    let (w, h) = (own.width, own.height);
    let sky = |f| mean(f, 0..w, 0..h / 12);
    // The floor in front of the camera's feet is nearer than the fog's end, and the far
    // floor, just under the horizon, is beyond it.
    let far = |f| mean(f, 0..w / 8, h * 9 / 20..h / 2);
    assert!(sky(&own)[2] > sky(&own)[0], "a blue sky: {:?}", sky(&own));
    assert!(sky(&red)[0] > sky(&red)[2] + 60.0, "{:?}", sky(&red));
    let (clear, lost) = (far(&red), far(&fogged));
    assert!(clear[1] > lost[1] + 20.0, "{clear:?} {lost:?}");
    assert!(lost[0] > lost[1] + 60.0, "the fog is red: {lost:?}");
    assert_eq!(sky(&red), sky(&fogged), "the sky is not fogged");
}

/// Clouds change the sky alone, by day and at night, and they drift.
#[test]
fn clouds_are_drawn_when_asked_for() {
    let jar = require_jar!();
    let dir = tmp("clouds");
    let world = stage_floor(&dir);
    let draw = |time: i64, clouds: Option<f64>| {
        let mut req = stage_request(&world, &jar, Mode::Hq);
        req.camera.pitch = -20.0;
        req.hq.clouds = clouds;
        req.sky = Sky::Vanilla {
            time: Some(time),
            sun_dir: None,
            hq: HqSkyModel::default(),
        };
        lumenwright::render(&req).unwrap()
    };
    let changed = |a: &lumenwright::Rendered, b: &lumenwright::Rendered| {
        a.rgba
            .chunks(4)
            .zip(b.rgba.chunks(4))
            .filter(|(p, q)| p.iter().zip(*q).any(|(x, y)| x.abs_diff(*y) > 8))
            .count()
    };
    for time in [6000, 18000] {
        let (clear, clouded) = (draw(time, None), draw(time, Some(0.0)));
        let share = changed(&clear, &clouded) as f32 / (clear.width * clear.height) as f32;
        assert!((0.05..0.95).contains(&share), "{time}: {share}");
        assert!(changed(&clouded, &draw(time, Some(400.0))) > 0, "{time}");
    }
}

/// A jack o'lantern's face burns out at night as Chunky shows it, and keeps its drawing when
/// the caller states how bright it looks, the same on the CPU and on a GPU.
#[test]
fn a_stated_look_keeps_an_emitter_from_burning_out() {
    let jar = require_jar!();
    let dir = tmp("emitter-face");
    let mut w = fixture::FixtureWorld::new();
    let block = |name: &str, props: &[(&str, &str)]| lumenwright::world::BlockState {
        name: format!("minecraft:{name}"),
        properties: props
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
    };
    for x in -8..=8 {
        for z in -8..=8 {
            w.set(x, 63, z, block("stone", &[]));
        }
    }
    w.set(0, 64, 0, block("jack_o_lantern", &[("facing", "south")]));
    let world = dir.join("world");
    w.write(&world).unwrap();
    let draw = |face: Option<f32>, backend: BackendKind| {
        let mut req = stage_request(&world, &jar, Mode::Hq);
        req.camera.pos = DVec3::new(0.5, 64.5, 3.0);
        req.camera.pitch = 0.0;
        req.backend = backend;
        req.hq.spp = 32;
        req.hq.emitter_face = face;
        req.sky = Sky::Vanilla {
            time: Some(18000),
            sun_dir: None,
            hq: HqSkyModel::default(),
        };
        lumenwright::render(&req).unwrap()
    };
    // The middle of the block, and the floor in front of it.
    let lit = |f: &lumenwright::Rendered| mean(f, 86..106, 44..64);
    let floor = |f: &lumenwright::Rendered| mean(f, 60..132, 95..108);
    let burnt = draw(None, BackendKind::Cpu);
    let kept = draw(Some(1.0), BackendKind::Cpu);
    let (b, k) = (lit(&burnt), lit(&kept));
    assert!(b[1] > k[1] + 20.0, "{b:?} {k:?}");
    assert!(lit(&kept)[0] > 40.0, "{:?}", lit(&kept));
    assert_eq!(
        floor(&burnt),
        floor(&kept),
        "the light it casts is the same"
    );
    if lumenwright::render::create_backend(BackendKind::Gpu).is_err() {
        eprintln!("skipping the GPU half: no GPU adapter");
        return;
    }
    let gpu = draw(Some(1.0), BackendKind::Gpu);
    for (a, b) in lit(&kept).iter().zip(lit(&gpu)) {
        assert!((a - b).abs() < 2.0, "{:?} {:?}", lit(&kept), lit(&gpu));
    }
}

/// A lit candle has its flame when the caller asks for one, and an unlit one has none.
#[test]
fn a_lit_candle_has_a_flame_when_asked_for() {
    let jar = require_jar!();
    let dir = tmp("candle-flames");
    let draw = |lit: &str, flames: bool, mode: Mode| {
        let mut w = fixture::FixtureWorld::new();
        let candle = |props: &[(&str, &str)]| lumenwright::world::BlockState {
            name: "minecraft:candle".into(),
            properties: props
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        };
        w.set(0, 64, 0, candle(&[("candles", "1"), ("lit", lit)]));
        let world = dir.join(format!("world-{lit}-{flames}-{mode:?}"));
        w.write(&world).unwrap();
        let mut req = stage_request(&world, &jar, mode);
        req.camera.pos = DVec3::new(0.5, 64.5, 1.5);
        req.camera.pitch = 0.0;
        req.entities.candle_flames = flames;
        req.sky = Sky::Vanilla {
            time: Some(18000),
            sun_dir: None,
            hq: HqSkyModel::default(),
        };
        lumenwright::render(&req).unwrap()
    };
    // Around the wick, half a block up in the middle of the frame.
    let wick = |f: &lumenwright::Rendered| mean(f, 92..100, 50..58);
    for mode in [Mode::Quick, Mode::Hq] {
        let (bare, lit) = (draw("true", false, mode), draw("true", true, mode));
        assert!(
            wick(&lit)[0] > wick(&bare)[0] + 60.0,
            "{mode:?}: {:?} {:?}",
            wick(&bare),
            wick(&lit)
        );
        assert_eq!(lit.missing_textures, Vec::<String>::new());
        // A flame is yellow; the missing texture is as bright in red and has no green.
        let w = wick(&lit);
        assert!(
            w[1] > w[2] + 20.0,
            "{mode:?}: not the flame's picture: {w:?}"
        );
        assert_eq!(
            draw("false", true, mode).rgba,
            draw("false", false, mode).rgba
        );
    }
}

/// What a frame draws as the missing texture or the missing cube is named in its result,
/// and a frame that lacks nothing names nothing.
#[test]
fn a_frame_names_what_it_could_not_find() {
    let jar = require_jar!();
    let dir = tmp("missing-named");
    let draw = |name: &str, block: &str, skin: &str| {
        let mut w = fixture::FixtureWorld::new();
        w.set(
            0,
            64,
            0,
            lumenwright::world::BlockState {
                name: block.into(),
                properties: Default::default(),
            },
        );
        let world = dir.join(name);
        w.write(&world).unwrap();
        let body = lumenwright::world::Entity::from_nbt(&std::collections::HashMap::from([
            (
                "id".to_string(),
                fastnbt::Value::String("minecraft:mannequin".into()),
            ),
            (
                "Pos".to_string(),
                fastnbt::Value::List([1.5, 64.0, 0.5].map(fastnbt::Value::Double).to_vec()),
            ),
            (
                "profile".to_string(),
                fastnbt::Value::Compound(std::collections::HashMap::from([(
                    "texture".to_string(),
                    fastnbt::Value::String(skin.into()),
                )])),
            ),
        ]))
        .unwrap();
        let bodies = [body];
        let mut req = stage_request(&world, &jar, Mode::Quick);
        req.stage.bodies = &bodies;
        lumenwright::render(&req).unwrap()
    };
    let whole = draw("whole", "minecraft:stone", "entity/player/wide/steve");
    assert_eq!(whole.missing_textures, Vec::<String>::new());
    assert_eq!(whole.missing_models, Vec::<String>::new());
    let lacking = draw("lacking", "nowhere:block", "nowhere:skin");
    assert_eq!(lacking.missing_textures, ["nowhere:skin"]);
    assert_eq!(lacking.missing_models, ["nowhere:block"]);
}

/// A villager's clothes are its type's and its profession's, and a worn head covers the
/// body's own: each changes the picture, and the head is counted as drawn.
#[test]
fn a_villager_is_dressed_and_a_worn_head_is_drawn() {
    use fastnbt::Value;
    let jar = require_jar!();
    let world = stage_floor(&tmp("dressed"));
    let of = |pairs: Vec<(&str, Value)>| {
        Value::Compound(pairs.into_iter().map(|(k, v)| (k.into(), v)).collect())
    };
    let text = |s: &str| Value::String(s.into());
    let draw = |id: &str, extra: Vec<(&str, Value)>| {
        let bodies = [staged(id, [0.0, 64.0, 1.0], extra)];
        let mut req = stage_request(&world, &jar, Mode::Quick);
        req.stage.bodies = &bodies;
        lumenwright::render(&req).unwrap()
    };
    let changed = |a: &lumenwright::Rendered, b: &lumenwright::Rendered| {
        a.rgba
            .chunks(4)
            .zip(b.rgba.chunks(4))
            .filter(|(a, b)| a != b)
            .count()
    };
    for id in ["minecraft:villager", "minecraft:zombie_villager"] {
        let trade = |p: &str, level: i32| {
            draw(
                id,
                vec![(
                    "VillagerData",
                    of(vec![
                        ("type", text("minecraft:plains")),
                        ("profession", text(p)),
                        ("level", Value::Int(level)),
                    ]),
                )],
            )
        };
        let none = trade("minecraft:none", 1);
        let smith = trade("minecraft:weaponsmith", 1);
        assert!(changed(&none, &smith) > 20, "{id}: a trade shows");
        let master = trade("minecraft:weaponsmith", 5);
        assert!(changed(&smith, &master) > 0, "{id}: the badge shows");
        assert_eq!(smith.missing_textures, Vec::<String>::new());
    }
    let bare = draw("minecraft:zombie", vec![]);
    let head = |item: &str| {
        draw(
            "minecraft:zombie",
            vec![(
                "equipment",
                of(vec![(
                    "head",
                    of(vec![("id", text(item)), ("count", Value::Int(1))]),
                )]),
            )],
        )
    };
    for item in ["player_head", "creeper_head", "skeleton_skull"] {
        let worn = head(&format!("minecraft:{item}"));
        assert!(changed(&bare, &worn) > 20, "{item}");
        assert_eq!(worn.entity_stats.items_rendered.get(item), Some(&1));
        assert_eq!(worn.entity_stats.items_skipped.get(item), None);
    }
}
