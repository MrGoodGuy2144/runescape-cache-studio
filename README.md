# RuneScape Cache Studio

**[Try the demo in your browser: rs3.qzz.io](https://rs3.qzz.io)** (nothing to install; it opens the RuneScape folder on your own computer)

Look inside the RuneScape 3 cache: browse items, NPCs and objects in 3D, play and save the
soundtrack, export sprites, textures and models, and see what a game update changed.
One program for Linux, Windows and macOS, nothing else to install.

A modern successor to [Viller's RuneScape Cache Tools](https://github.com/villermen/runescape-cache-tools).

[![Trying on outfits in the model viewer](docs/model-viewer.webp)](docs/model-viewer.mp4)

*Trying on outfits in the model viewer. This is a smaller preview: [download the video](docs/model-viewer.mp4?raw=true) for full quality.*

[![Flying from the world map into the desert and through Menaphos in street view](docs/street-view.webp)](docs/street-view.mp4)

*Street view: from the world map down into the desert, and through Menaphos. This is a smaller preview: [download the video](docs/street-view.mp4?raw=true) (30 MB, 1440p, 60 fps) for full quality.*

## Examples

<p align="center">
<a href="docs/magic-staff.gif"><img src="docs/magic-staff.webp" width="400" alt="A running character in the best magic outfit with a staff, turning once around"></a>
<a href="docs/melee-two-handed.gif"><img src="docs/melee-two-handed.webp" width="400" alt="A running character in the best melee outfit with a two-handed weapon, turning once around"></a>
</p>
<p align="center"><em>GIFs saved by the program, with a transparent background and a full turn of the camera. These are smaller previews.<br>Download them for full quality: <a href="docs/magic-staff.gif?raw=true">magic staff</a> (18 MB), <a href="docs/melee-two-handed.gif?raw=true">melee two-handed</a> (18 MB)</em></p>

| | |
| --- | --- |
| [![NPCs](docs/npcs.png)](docs/npcs.png)<br>NPCs with their animations and properties | [![Objects](docs/objects.png)](docs/objects.png)<br>Objects on one of the game's own floors and skies |
| [![Search everything](docs/search-everything.png)](docs/search-everything.png)<br>Search everything at once | [![Sound effects](docs/sound-effects.png)](docs/sound-effects.png)<br>Play and save sound effects |

## What it does

- **Game data:** items, NPCs, objects, quests, achievements, visual effects, enums, structs and
  parameters, with search, readable properties and links between them.
- **Search everything** at once by name or number: all game data, music, sounds, models, sprites and
  textures. It can also look inside descriptions, options and quest requirements,
  and "Newest" shows what was added to the game last.
- **World map:** every surface, cave and floor drawn from the game's map files, with the names and icons of the game.
  Move and zoom it, find places and objects by name, step through every place where an object stands, and click a
  tile to see and open what is on it. Any part can be saved as a picture. People and monsters are not drawn on it, but can be searched for. A list of over 700 dungeons and other maps takes you to each of them, and
  one button switches between the surface and the caves below it, and a click on the icon of an entrance
  goes through it. The icons of transport, such as ships, fairy rings, lodestones and gliders, open a menu of the places
  they lead to. The game does not store most of those routes, so they come from a list made with the RuneScape Wiki. With another you see the detailed map of the
  [RuneScape Wiki](https://runescape.wiki/w/RuneScape:Map) instead (CC BY-NC-SA 3.0, needs a connection the first time).
- **Creator's Kit:** make your own scenes, after the RuneLite plugin
  [Creator's Kit](https://github.com/ScreteMonge/creators-kit) by ScreteMonge.
  - *Scene maker:* put characters, NPCs, items, objects and effects into the world of the game or onto an empty stage
    (also as a green screen), and give them paths, animations, effects, texts, prayer icons, health bars and hitsplats on a timeline.
    The camera has keyframes too, and can follow somebody. Save the scene as an MP4 or GIF film.
    MP4 needs the free program [ffmpeg](https://ffmpeg.org).
  - *Model anvil:* put several models together into one, move, scale, turn and mirror their parts, and swap their colours and
    materials. A hat or other piece can be attached to any creature, and moves with it. Use the result in scenes, or save it as GLB, STL or OBJ.
- **Street view:** click it above the world map and then any place, and you stand there, with the buildings, plants, water,
  light, fog and sky of that part of the game around you. Drag to look, click the ground or use W A S D to walk, climb
  stairs or fly. Right-click a thing or a person to open its page. People and monsters stand at their known places, most
  of them from the RuneScape Wiki. A small map shows where you are, what you see can be saved as a picture, and the draw distance can be changed. T locks on to
  the person or thing you point at: the view stays on it while you walk, and going sideways or dragging circles around it.
  The mouse wheel or the right stick up and down zooms in on it. M opens a menu with its animations, and the one you choose
  plays until you let go. *Sky* shows the same sky everywhere, and *View > Place names* writes the name of a town or dungeon
  across the picture when you enter it. *Real steps* walks as on foot, at the pace of the game.
  People and things that are only there during a quest or an event are left out unless *Quest-only stuff* is on.
  The map flies down into it and back up. The *View* menu has idle animations for people, monsters and things, and how
  far away shadows are drawn. It needs a graphics card.
- **Full screen:** F11 or the last button above the map shows only the map or the world, and H hides the HUD: names, hints,
  the small map and the crosshair.
- **Controller:** the world map and street view work with a game controller. On the map the left stick moves, the triggers
  zoom, A (Cross) chooses what is in the middle, Y (Triangle) stands there, X (Square) goes below ground, and the
  directional buttons change the floor or go through the places found. In street view the sticks walk and look, a shoulder
  button is faster, A opens what you look at, pressing the right stick locks on to it (it then only zooms, and the left one goes around), pressing the left stick then opens its animations, X flies and Y goes back to the map. Menu (Options)
  is full screen and View (Create) hides the HUD. B (Circle) goes back.
- **On the map:** items, NPCs, objects and quests have a list of every known place where they are, and each is a link to
  the map. Objects and quests come from the game's files. The game stores only few places of NPCs, so most of those, and
  the items on the ground, are from the [RuneScape Wiki](https://runescape.wiki) (`src/places.txt`, CC BY-NC-SA 3.0).
- **Interfaces:** the game's windows, menus and bars put together from their parts, in the game's own fonts. Search for any
  text in them, and click a part to see its sprite, model or text. Things the game fills in while it runs are missing.
- **Used by:** what uses an item, model, sprite, sound and so on, from quests to interfaces.
- **Side by side:** two things next to each other, turning together, with the differences between them.
- **Wiki links:** items, NPCs, objects, quests, achievements, transmogrifications and music open their page
  on the [RuneScape Wiki](https://runescape.wiki), with the Wiki button or a right-click in any list.
- **History:** go back and forward as in a browser; right-click the arrows to jump to any item, track or other thing you opened before.
- **Categories:** filter items by type, worn slot or game group, NPCs by level, objects by action, quests by
  status (enabled or disabled), difficulty, length, series or age, and more. Filters combine, and the result can be exported.
  Achievements can also be sorted by RuneScore.
- **3D view** of every model, with textures, wireframe and a large view. Put it on a plain
  colour or any of the game's own grounds, with one of the game's skies behind it and a tile grid if you like.
- **Model viewer:** dress a man or woman in anything the game has, with the right stance for the weapon.
  Over a thousand ready-made outfits: best in slot for each combat style, matching armour, god sets, Barrows, rares, holidays, skill capes and
  costumes. Choose hair, beard and the game's own colours, mix single pieces, and save your own outfits.
- **Animations:** NPCs, objects and effects move by themselves. Pick any other animation made for
  the same skeleton, or type a number; pause, slow down or drag through it. Let them run on the spot, across
  the ground at the speed of their feet, or past the camera. Chat heads, worn
  items and the shapes of an object can be chosen too.
- **Transmogrifications:** every item that turns the player into something else, with a man or woman
  changing into each of its forms. The game's own animation is used where the files have one; for the
  rest a puff of smoke is added. The files do not say which item belongs to which form, so that list
  is part of the program; guesses are marked.
- **Save models** as GLB (Blender, also with bones and one or all of its animations), STL (3D printing), a
  picture or a looping GIF. The gear next to the save menu, or the settings, have the file type (PNG, WebP or JPG), shape, size up to 5000 pixels and background of
  pictures, and the frames per second, size, quality, speed, turning (the camera or the model) and transparent background of GIFs. Sparks, smoke and glows of models are shown too, and can be switched off. Trails of auras stay behind on the ground when the character walks or runs.
  The quality of the view can be set from fast to best. The graphics card draws it (OpenGL 3.3 or
  OpenGL ES 3); without a suitable one the processor draws the same pictures, only slower.
- **Music:** all titled tracks with a player and your own playlists. Save as OGG, FLAC or WAV with tags.
- **Sound effects, sprites, textures** and every raw file. Many sprites are pieces of a larger picture, such as
  login screens, maps and buttons; one click puts them together.
- **What changed:** after an update of the game the program tells you and shows what is new. It keeps small
  snapshots by itself for that (can be switched off); you can also save your own, or compare two cache folders.
- **Favorites:** star anything, also floors and skies, and find it again on one page.
- **Export** everything at once, your favorites, or one kind in bulk: JSON, CSV, PNG, GLB, OGG/FLAC/WAV or raw files.
- **New versions** of the program are announced on the first page. For that it asks GitHub at the start; a setting turns it off.
- **Missing files** are downloaded from Jagex's content server on request, or use the program
  without the game installed ("Live from Jagex").

The game's own files are only read, never changed. Downloads, snapshots and settings are kept in
the program's own data folder. The older Java cache format (`main_file_cache.dat2`) can be opened too;
only its raw files, sprites and similar are likely to be useful, because the data formats have changed.

## Keys

Ctrl+F search a list, Ctrl+Shift+F search everything, arrow keys walk through a list, Space play or pause, Alt+Left / Alt+Right back and forward.
Drag to turn a model, right-drag to move it, scroll to zoom.

## Command line

    runescape-cache-studio info
    runescape-cache-studio list items whip
    runescape-cache-studio list items --category Potions   (--category ? shows all categories)
    runescape-cache-studio search "abyssal whip"      (--inside also looks at descriptions)
    runescape-cache-studio search --newest            (the newest things of every kind)
    runescape-cache-studio show item 4151
    runescape-cache-studio used sprites 541           (what uses it)
    runescape-cache-studio map varrock.png --at 3212,3428 --tiles 200,150   (--wiki takes the map of the wiki)
    runescape-cache-studio --download export music --format flac --out Music
    runescape-cache-studio snapshot before-update
    runescape-cache-studio compare before-update

`--cache FOLDER` picks a cache, `--live` reads everything from Jagex. `--help` shows the rest.

## Building

Install [Rust](https://rustup.rs) and a C compiler, then `cargo build --release`.
Linux also needs the headers of ALSA and udev (`libasound2-dev libudev-dev` on Debian and Ubuntu, `alsa-lib systemd-libs` on Arch).
`./install-linux.sh` adds it to the application menu.

## Credits

Based on the ideas of RuneScape Cache Tools by Villermen (MIT). The data layouts were checked
against [rsmv](https://github.com/skillbert/rsmv) by Skillbert; no code was taken from it.

The Creator's Kit follows the RuneLite plugin of the same name by ScreteMonge (BSD 2-Clause, see [THIRD-PARTY.md](THIRD-PARTY.md)).

Not made or supported by Jagex. RuneScape and its content belong to Jagex Ltd.
MIT license.
