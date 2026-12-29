# The library

[Lumenwright](../README.md)

## Using the crate


The library is on crates.io as `lumenwright`, with its kernel `lumenwright-kernel`:

```toml
[dependencies]
lumenwright = "0.5.0"                                                         # CPU, Metal, Vulkan, DX12
# lumenwright = { version = "0.5.0", default-features = false }              # CPU only
# lumenwright = { version = "0.5.0", default-features = false, features = ["gpu"] }
```

The `cuda` feature embeds the kernel's PTX, which `scripts/build-ptx.sh` builds in a clone of
this repository (nightly Rust and the `nvptx64-nvidia-cuda` target). In a clone it is found in
`target/ptx/`; from crates.io, set `LUMENWRIGHT_PTX` to the file the script wrote. Without it
the build stops and says so; nothing is downloaded. See [Library](#library) for the API.

## Library

`lumenwright::render(&Request)` draws one frame and returns a `Rendered`. The request names
every input: the world (a save directory, or a `World` you opened) and the inclusive chunk
rectangle to load, the client jar and resource packs as paths, the camera, the mode, the
backend, the size, the quick and HQ options, which entities to draw, the stage, and the sky. The sky is
either vanilla's at a time of day (`Sky::Vanilla`) or the colours and sun you state
(`Sky::Stated`).

The stage (`Stage`) holds bodies placed for this picture alone, and a test for the saved ones
it leaves out; the save is never written. A body is a `world::Entity`, made from a compound
as `/summon` would take it (`Entity::from_nbt`, with `id`, `Pos` and `Rotation`), and its
`world::Posture` is the moment it is caught in: riding, the head's yaw, how far through a
walk or a blow, the item it is using, aggressive, dying. `Posture::joints` sets a part's
rotation by hand, or hides it; `scene::entities::EntityModels::part_names` lists a kind's
parts.

A stated sky (`StatedSky::new(quick, hq)`) is drawn as given: quick mode draws your colours
and sun, HQ mode traces your Chunky sun and sky, and the environment is sampled at the
world's `DayTime`. Stand it at a tick (`.at(StatedTick::new(time, look))`) and what the
client derives from the tick alone is drawn from the environment there, as `Sky::Vanilla`
at that `time` draws it: the sunrise glow, the moon and the stars in both modes, and in HQ
mode the look you ask for (`SkyLook::Game`, `ByTime` or `Chunky`), with your `hq` as its
Chunky part. `QuickSkyColours::vanilla` gives the colours `Sky::Vanilla` derives, so a
stated sky built from them and `sky::hq_sky` at the same sun draws the vanilla frame byte
for byte. Weather is not expressed: the game's look draws a clear sky.

```rust
use std::path::Path;
use lumenwright::glam::DVec3;
use lumenwright::render::{BackendKind, Mode};
use lumenwright::scene::camera::Camera;
use lumenwright::world::Dimension;
use lumenwright::*;

let camera = Camera { pos: DVec3::new(18.5, 73.6, 22.5), yaw: 150.0, pitch: 18.0, fov_y: 70.0 };
let frame = lumenwright::render(&Request {
    world: WorldSource::Dir { path: Path::new("saves/MyWorld"), dimension: Dimension::Overworld },
    chunks: ChunkRect::around(camera.pos, 8),
    jar: Path::new("minecraft-1.21.11-client.jar"),
    unifont: None,
    resource_packs: &[],
    camera,
    mode: Mode::Quick,
    backend: BackendKind::Auto,
    width: 1280,
    height: 720,
    entities: EntityPolicy::default(),
    stage: Stage::default(),
    quick: QuickOptions::default(),
    hq: HqOptions::default(),
    sky: Sky::default(),
    sky_biome: None,
})?;
// frame.rgba: RGBA8, top row first. frame.backend, frame.backend_fallback,
// frame.timings, frame.entity_stats, frame.block_entity_stats: what was drawn and how.
// frame.missing_textures, frame.missing_models: what was drawn magenta and black because no layer has it.
```

`render` does not look for a jar, use the network, write files or print. When it refuses a
request before drawing (a missing jar, an empty image, no chunks in the rectangle), the
error holds a `RequestError` you can match with `err.downcast_ref::<RequestError>()`. On the
CPU backend the same request gives the same bytes whatever the thread count.

The library crate holds no command-line code, no jar resolver and no downloader. Its default
feature, `gpu`, adds the Metal, Vulkan and DX12 backends; `cuda` adds the CUDA backend. With
the default features it compiles no C code, so it cross-checks for Linux, macOS and Windows
targets without a cross C compiler. The `lumenwright render` command calls the same
function, so the command and the library draw the same pixels.
