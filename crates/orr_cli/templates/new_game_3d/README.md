# {{name}}

A small 3D physics game made with the Orrery engine. Roll the blue ball with the arrow keys, W A S D or a gamepad, push the crates around and collect the five gold gems.

## Run

```sh
cargo run --profile iterate
```

The first build compiles the engine and takes several minutes. Later builds only compile what changed.
Close the window or press Escape to quit. P (Start on a gamepad) pauses: on that screen R starts over, S saves the game, L loads a save, G sets full screen, vertical sync, a frame limit and quality, V sets the volume of the music and the effects and C changes the keys. The last three are remembered.
The game also saves by itself every 30 seconds and when the window closes: the last three of these are `auto`, `auto-2` and `auto-3` in the list of L.
After the last gem, Enter plays again. F10 makes the graphics simpler for a slow computer (high, medium, low) and is remembered. To save a picture of the game after 60 ticks without playing:

```sh
cargo run --profile iterate -- --ticks 60 --screenshot shot.png
```

## Change the level

`scenes/level.scene.yaml` is the start of the level: the ball, the floor, the walls, the crates, the gems and the sun.
Change a number, for example a `pos`, save and run again. No rebuild of the code is needed.

For more levels, add a scene file for each, name them in `main` with `.levels([data_file("scenes/level2.scene.yaml")])`, call
`orr_sim::level::register(builder)` in `register` and go to one in a rule with `level::enter(ctx.frame, 1)`.
"다음 레벨로 넘어가기" in `docs/getting-started.md` of the engine shows how, and what happens to the score.

To move things with the mouse, open the file in the Orrery editor. Run this in the engine folder:

```sh
cargo run --release -p orr_editor -- --game yard3d --scene <this folder>/scenes/level.scene.yaml
```

Pick a body in the Hierarchy, move it with the gizmo, then use `File > Save`. Saving writes one field per line.

- The editor shows the level with its own colors and camera, not the ones of your game.
- `Play` in the editor runs the physics only. Your rules in `src/main.rs` (keys, gems, score) are not part of the editor.
- This opens the level file on its own. To edit your running game instead, see below.

## Test the rules

```sh
cargo test --profile iterate
```

`src/tests.rs` plays the level without a window, in a moment: it holds keys, runs ticks and looks at the entities and events.
Add a test for each rule you write. `edit` sets up the state that a test is about. `check_replay` plays the same input again and fails
when the rules use something outside of the game state, such as the clock or a `HashMap`, which breaks saves and network games.

A bug that you met while playing can be a test too. Play it with `cargo run --profile iterate -- --record src/bug.orrp`, then
run it with `RulesTest::<Roll>::from_recording(include_bytes!("bug.orrp"))` and `game.run(game.recorded_ticks())`.

## See what is slow

```sh
cargo run --profile iterate -- --times
```

A panel shows how long a picture, a tick and each rule take, and the terminal prints the whole run when you quit.
With `--replay src/bug.orrp` it measures the same play before and after a change.

## Look at the running game

```sh
cargo run --profile iterate --features orr_app/erp -- --erp --erp-dev
```

The editor can attach to the game while it runs. In the engine folder:

```sh
cargo run --release -p orr_editor -- --connect ws://127.0.0.1:7777
```

It shows your entities and components. Press `Stop` to change the level, then `File > Save`.
It draws your bodies in 3D, where you can pick and move them.

The game runs as usual and also answers `orr` from another terminal (`orr` is the engine tool that made this project):

```sh
orr scene --components          # entities and their components
orr sim stop                    # stop to change the level; the window shows it
orr set player Body.pos=[3,3,1]
orr save --write                # keep it in scenes/level.scene.yaml
orr sim start
orr sim play
```

`orr undo` takes a change back, and `orr sim pause` and `orr sim step` stop and step a running game.
`--erp-dev` lets every program on this computer do this. `orr pack` builds the game without it.

## Share

```sh
orr pack
```

`orr` is the engine tool that made this project. If it is not on your PATH, type its full path.
Builds a release version into `dist/{{name}}`: the program, the `scenes` and `assets` folders,
and `licenses` with the license texts players must get.
Give the whole folder to the player, who double-clicks the program. `orr pack --zip` also writes
`dist/{{name}}.zip`, one file to send or upload; the player unpacks it first. `orr help pack` has the details.

## Play over the network

The game starts with one seat. For two windows, add `.players(2)` after `App::<Roll>::new()`, then
run one with `--host` (or `--host 0.0.0.0:7777` for another PC) and one with `--connect <addr>`,
as in `cargo run --profile iterate -- --host`.
Every player needs the same `scenes` folder and build. The second player moves nothing until
`push_player` in `src/main.rs` reads `PlayerSlot(1)`.

Restart (`R` on the pause screen and after the last gem) only works in a game you play alone. For a networked game write a
`Command` that resets the frame; `docs/tutorial/step2-solo.md` in the engine folder has one.

## Change the rules

- `src/main.rs` holds the whole game: the rules first, then the drawing. `src/tests.rs` tests the rules.
- `screens` in `src/main.rs` is the pause and win screen. `Screens::new` in place of `Screens::playing` adds a title screen.
- When `read_input` reads a new key, add a `KeyRow` for it in `screens`, so that players can change it too.
- `ctx.draw().picture(ScreenRect::new(x, y, w, h), Picture::new(name), [1.0; 4])` in `Hud` shows a PNG on the screen, such as a heart
  or an icon. Register it in `main` with `.image_file(name, data_file(..))`.
- `assets/icon.png` is the icon of the window: a square PNG, at most 1024x1024 (256x256 is a good size). Windows and Linux with X11 show it.
  On Windows `orr pack` also makes it the icon of the program file.
- `version` and `[package.metadata.orrery]` (`title`, `company`, `copyright`) in `Cargo.toml` are what Windows shows in
  the properties of the packed program. The title of the window is `.title(..)` in `src/main.rs`.
- `assets/pickup.wav` is the pickup sound (CC0, free to use): replace it with your own WAV or Ogg Vorbis file. For another sound add a
  `.sound_file(..)` line, `emit` an event in the rules, and name the sound for it in `.on_event_sound(..)`.
  `.on_event_sound_at(..)` with `SoundAt::new([x, y, z], "pickup")` plays it from a place: on its side, and quieter far away.
- `.on_event_burst(..)` in `main` makes the dots that fly apart where something was picked up. `Burst` has their `count`, `size`,
  `speed`, `seconds`, `push` and `gravity`. The event says where it happened, so give your own events a place too.
- `.on_event_popup(|picked: &Picked| Some(..))` with `Popup::new([x, y, z], color, "+1")` does the same with a text that rises and fades.
- `.on_event_shake(|_: &Hit| Some(Shake::new(0.3)))` shakes the picture for a moment at an event of your own, such as a hit.
- `.on_event_flash(|_: &Hit| Some(Flash::new([0.9, 0.1, 0.1, 0.35])))` lays a color over the world that fades. Black with the
  opacity 1.0 shows a new level out of the dark.
- `assets/theme.ogg` is the background music (CC0, free to use): replace it with your own WAV or Ogg Vorbis file, which plays in a loop.
  `.bus_volume(Bus::Music, ..)` in `src/main.rs` is how loud it starts. `.music(|frame| ..)` names the track, so a level can have
  its own: add a second `.sound_file` and choose by `frame.level()`. One track goes over into the next in a second. For a game
  without music delete the `theme`, `.music` and `Bus::Music` lines in `main` and the `MUSIC` row in `screens`.
- A save holds the whole level as it was, so a change of `scenes/level.scene.yaml` shows in a new game, not in an old save.
  Raise `SAVE_VERSION` in `src/main.rs` when you add or change a component: the game then refuses the old saves with a clear message.
  The saves are in the folder `saves` next to `crash.txt` (see below). A networked game has none.
- When the game dies, `crash.txt` says why. It is in `%LOCALAPPDATA%\orrery\games\{{name}}` on Windows and in
  `~/.local/share/orrery/games/{{name}}` on Linux. `crash.orrp` beside it is the game that died:
  `--replay crash.orrp` plays it again up to the same tick, in the same version of the game. Ask your players for
  both files; nothing is sent by itself.
- Read your own files through `data_file` in `src/main.rs`, so they are found after packing too.
- `Cargo.toml` points at the engine folder. Update the `path` values if you move the engine.
- The engine tutorial is in `docs/tutorial` of the engine folder.
