# Known limitations

[Lumenwright](../README.md)

## Known limitations (v0.1)

See [docs/SCOPE.md §3](SCOPE.md). The main gaps:
* Shulker boxes and the conduit are not drawn. Chests are drawn closed and bells at
  rest; sign text is drawn without italic, underline or obfuscation.
* Items that vanilla draws in Java code are not drawn, the shield, the trident and heads excepted: chests, beds,
  banners, shulker boxes, decorated pots, the conduit and copper golem statues. They
  are counted in `items_skipped`. A filled map in a frame shows the map item, not its
  picture; armour trims and the elytra are not drawn.
* Entity layers drawn: a villager's clothes and badge, the sheep's fleece and dyed undercoat, the eyes of spiders, cave
  spiders and endermen, the warden's bioluminescence, the happy ghast's harness and the
  camel's saddle, the drowned's outer layer. Not drawn: other second-texture layers (the
  stray's and bogged's outer layers, the phantom's eyes, horse and llama equipment, the wither's
  armour, the happy ghast's ropes), and the warden's pulsating spots, heart and tendrils,
  whose glow is a quarter strength or nothing at tick 0. Glowing eyes and the glow of the
  allay, glow squid and wither light themselves in quick mode only; HQ mode draws them lit
  by the scene, as Chunky draws entities.
* A saved entity carries no animation state, so it is drawn at rest; a program can state the
  moment (`Posture`). Humanoids are posed by `HumanoidModel.setupAnim` for walking, riding,
  attacking, using an item, crouching, swimming, sleeping and dying; quadrupeds for walking;
  other kinds take the head's turn where their model has one, and joints set by name. Not
  transcribed: a spear's charge, the details of elytra flight, a skeleton's melee swing,
  piglins' poses, the spyglass, horn and brush, the bed under a sleeper, and the red tint of
  a hurt body.
* A body's eyes, where quick mode reads its light, are taken at the default 0.85 of its
  height; kinds that state another eye height are read at that default too.
* The enchantment glint and the outline of a `Glowing` entity are not drawn.
* A display's `brightness` lights it in quick mode, as in the game. HQ mode lights it by the
  scene, as it lights every body; a displayed block that emits light (a lantern, a sea
  lantern) is an emitter there, though in the game it lights nothing around it.
* Entities are posed as their models pose them at rest at tick 0 (the ghasts' tentacles
  at the middle of their swing): a parrot stands, an axolotl rests on the ground, a squid
  lies where it is placed. Babies draw their own model where vanilla bakes one that is not
  the adult halved (the ghastling, the baby turtle and camel); others are the adult at half
  scale. The bat is not drawn: its pose is a keyframe animation.
* A boat on water shows the water inside its hull; vanilla masks it with the boat's water
  patch. A minecart is turned by its stored yaw and pitch, which follow its rail; vanilla
  turns it by the rail itself, a few thousandths of a block off. A firework rocket is its
  item turned to the camera, with no trail.
* HQ mode's sea beyond the loaded chunks is Chunky's water plane, off by default
  (`--water-plane`, [docs/research/sea-horizon.md](research/sea-horizon.md)); without it a
  level frame over an ocean shows the loaded sea's edge below the horizon. HQ mode draws no
  render-distance fog. The environmental fog it lays when `HqOptions.fog` asks for it fades a
  distant thing to the sky's colour at the horizon behind it; the client fades the whole frame
  to one colour. That fog lies over what the lens sees first: a reflection or a surface behind
  glass is not fogged by its own distance.
* Smooth fluid surfaces, weather and biome blending are not implemented. Clouds are drawn in
  HQ mode alone, when `HqOptions.clouds` asks for them: the client's fancy clouds, seen by the
  lens and absent from reflections and light. A camera inside a cloud sees out of it. In quick
  mode the End's sky box is drawn as its fog colour, the dark disc vanilla draws below the
  horizon for a camera under sea level is not drawn, and the lightmap's daylight still
  follows the pre-1.21.11 day curve.
* HQ mode lights emitters as Chunky does, and Chunky's emitter sampling is not a light
  transport estimate: it picks one emitter near the surface without dividing by the pick's
  probability, so a surface among many emitters gets the average of their light rather
  than the sum, and an emitter farther than 10 to 19 blocks along an axis (by where the grid
  cells fall) is never sampled; it lights a surface only through bounced paths that meet it.
  The lens sees an emitter at the strength of the light it emits, which burns its texture
  out at night and shows a dim block such as glow lichen white; `HqOptions.emitter_face`
  states how bright it looks instead, and is off by default.
* Particles are not drawn. A campfire's fire is in its block model; a candle's flame is a
  particle, drawn over each lit wick only when `EntityPolicy.candle_flames` asks for it, at
  the size and place the client's particle is born, without its drift and shrinking. In HQ
  mode it emits by its own small face, which is less light than the game gives a candle.
* Not yet ported from Chunky: biome blending, its candle and campfire flame particles, its
  fancier translucency, water shading, metals and its Nishita sky
  ([docs/research/chunky-parity.md](research/chunky-parity.md)).
* Chunky has no time of day. Under `--sky chunky` HQ mode keeps Chunky's sky while any part
  of the sun's disc is above the horizon; below it, the sky falls to a night's 3% at the end
  of civil twilight (the sun 6° below the horizon), and the sun gives no light from below the
  horizon. Those two rules are Lumenwright's own. The default game sky has none.
* On the client's day plateau HQ mode's emitters are off unless `--emitter-intensity` states
  one, as in Chunky's default scene: a room lit only by lanterns is dark at noon
  ([docs/research/daylight-emitters.md](research/daylight-emitters.md)).
* The game's sky draws no weather, and HQ mode's lanterns are Chunky's emitters,
  not the game's block light ([docs/research/game-sky.md](research/game-sky.md)).
