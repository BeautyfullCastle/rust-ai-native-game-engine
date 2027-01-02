# {{name}}

A small 2D game for two players made with the Orrery engine, on one screen or over the network.
Collect 30 points together. A yellow coin is 1 point. A big green coin needs both players at the same time and gives 3 points to each.

## Run

```sh
cargo run --profile iterate
```

The first build compiles the engine and takes several minutes. Later builds only compile what changed.
The window starts with a menu: `PLAY ON THIS COMPUTER` is the game on one screen.
Player 1 (blue) moves with W A S D, player 2 (orange) with the arrow keys or the first gamepad. A second gamepad moves player 1.
P (Start on a gamepad) pauses the game. On that screen R starts a new round, G sets full screen, vertical sync and a frame limit,
V sets the volume of the music and the effects and C changes the keys. The last three are remembered. Escape goes back to the menu,
and in the menu it quits. On a gamepad it is Start and then the left trigger, or the left trigger alone on the win screen. Every game from the menu starts from the beginning.
To save a picture of the game after 240 ticks without playing:

```sh
cargo run --profile iterate -- --ticks 240 --screenshot shot.png
```

## Play over the network

Each player has a window and can use W A S D, the arrow keys or a gamepad in it. One player chooses `HOST A NETWORK GAME` in the menu.
The other player chooses `JOIN A NETWORK GAME`, which lists the games of the local network and of this computer, and picks one. When it
is not in the list, type the address that the window of the host shows, such as `192.168.0.5:7777`, or copy it there with Ctrl+C,
send it, and paste it with Ctrl+V. This also works in a packed game.
The firewall of the host must let the program in on port 7777 (TCP for the game, UDP for the list).
The command line does the same without the menu:

```sh
cargo run --profile iterate -- --host
cargo run --profile iterate -- --connect 127.0.0.1:7777     # in another terminal
```

For two computers in the same network use `--host 0.0.0.0:7777`, and give `--connect` the address of the host, such as `192.168.0.5:7777`.
The menu always hosts for the whole network, on port 7777; `--host` alone is for this computer only.

- Until both players are there, the window says that it waits and which address the other one connects to. Escape goes back
  to the menu. `.join_words(..)` and `.start_menu(..)` in `src/main.rs` can change the words.
- Both need the same build and the same `scenes` folder, else the host refuses the other window.
- The pause screen does not stop the game, because the other player still plays. Either player can start a new round.
- A player who loses the connection turns gray and stands still. To take the seat again, press Escape (or start the game again) and choose
  `GO BACK TO` in the menu (`.remember_join(..)` keeps the last game), or use the `--slot` and `--token` that the terminal printed. When the host closes the game or goes back to the menu, it is over for both.
- A window that lost the host stands still and says CONNECTION LOST; Escape or the left trigger goes back to the menu. `draw_connection_lost` in `src/main.rs` draws it.
- The connection is not encrypted: it is for the same computer or a network you trust. `docs/tutorial/step4-local-server.md` and
  `step5-reconnect.md` in the engine folder explain how it works.

## Test the rules

```sh
cargo test --profile iterate
```

`src/tests.rs` plays the level without a window, in a moment: it holds keys, runs ticks and looks at the entities and events.
Add a test for each rule you write. `edit` sets up the state that a test is about and `signal` cuts a connection. `check_replay` plays the same input again and fails
when the rules use something outside of the game state, such as the clock or a `HashMap`: the windows of a network game would then differ.

A bug that you met while playing can be a test too. Play it with `cargo run --profile iterate -- --record src/bug.orrp`, then
run it with `RulesTest::<Together>::from_recording(include_bytes!("bug.orrp"))` and `game.run(game.recorded_ticks())`.
`--record` works in a network game too, with `--host`, `--connect` or a choice in the menu: each window writes its own file.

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
The viewport shows a marker where each entity is, which you can pick and drag. The shapes and colors are in the game window.

The game runs as usual and also answers `orr` from another terminal (`orr` is the engine tool that made this project):

```sh
orr scene --components          # entities and your components
orr sim stop                    # stop to change the level; the window shows it
orr set player_1 Pos.x=3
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

## Change

- `scenes/level.scene.yaml` is the start of the level: where the players and the first coins are.
- For more levels, add a scene file for each, name them in `main` with `.levels([data_file("scenes/level2.scene.yaml")])`, call
  `orr_sim::level::register(builder)` in `register` and go to one in a rule with `level::enter(ctx.frame, 1)`.
  "다음 레벨로 넘어가기" in `docs/getting-started.md` of the engine shows how, and what happens to the score.
- `src/main.rs` holds the whole game: the rules first, then the drawing. `src/tests.rs` tests the rules.
- The rules may only use the frame, the inputs, the commands and `ctx.rng()`. A rule that reads the clock, a file or a value of the view
  gives another result on the other computer.
- A window changes the game in two ways: the input (`read_input`) for what a player holds, and a command (`Restart`) for what happens once.
- `on_player` in `src/main.rs` decides what happens when a player leaves or comes back.
- For more players raise `PLAYERS`, add a `Player` with the next `slot` to the level, a color to `COLORS` and controls to `read_input`.
  The host waits until all of them are there.
- `screens` in `src/main.rs` is the pause screen. `Screens::new` in place of `Screens::playing` adds a title screen.
- When `read_input` reads a new key, add a `KeyRow` for it in `screens`, so that players can change it too.
- This game has no saves, because a networked game cannot load one. The 2D template (`orr new <folder>`) shows them.
- `ctx.draw().picture(ScreenRect::new(x, y, w, h), Picture::new(name), [1.0; 4])` in `Hud` shows a PNG on the screen, such as a heart
  or an icon. Register it in `main` with `.image_file(name, data_file(..))`.
- `assets/icon.png` is the icon of the window: a square PNG, at most 1024x1024 (256x256 is a good size). Windows and Linux with X11 show it.
  On Windows `orr pack` also makes it the icon of the program file.
- `version` and `[package.metadata.orrery]` (`title`, `company`, `copyright`) in `Cargo.toml` are what Windows shows in
  the properties of the packed program. The title of the window is `.title(..)` in `src/main.rs`.
- `assets/pickup.wav` is the pickup sound (CC0, free to use): replace it with your own WAV or Ogg Vorbis file. For another sound add a
  `.sound_file(..)` line, `emit` an event in the rules, and name the sound for it in `.on_event_sound(..)`.
  `.on_event_sound_at(..)` with `SoundAt::flat([x, y], "pickup")` plays it from a place: on its side, and quieter far away.
- `draw_order` in `impl View2D for Look` says what lies in front: `-item.transform.pos.y` for a game seen from above, else any number.
- `.on_event_burst(..)` in `main` makes the dots that fly apart where something was picked up. `Burst` has their `count`, `size`,
  `speed`, `seconds`, `push` and `gravity`. The event says where it happened, so give your own events a place too.
- `.on_event_popup(..)` writes the points that rise from a coin. `Popup` has their `size`, `rise` and `seconds`.
- `.on_event_shake(|_: &Hit| Some(Shake::new(0.3)))` shakes the picture for a moment at an event of your own, such as a hit.
- `.on_event_flash(|_: &Hit| Some(Flash::new([0.9, 0.1, 0.1, 0.35])))` lays a color over the world that fades. Black with the
  opacity 1.0 shows a new level out of the dark.
- `NameTag` writes the name over each player. `ctx.draw().label([x, y], size, color, text)` puts a text over any place of the world.
- `assets/theme.ogg` is the background music (CC0, free to use): replace it with your own WAV or Ogg Vorbis file, which plays in a loop.
  `.bus_volume(Bus::Music, ..)` in `src/main.rs` is how loud it starts. `.music(|frame| ..)` names the track, so a level can have
  its own: add a second `.sound_file` and choose by `frame.level()`. One track goes over into the next in a second. For a game
  without music delete the `theme`, `.music`, `.menu_music` and `Bus::Music` lines in `main` and the `MUSIC` row in `screens`.
- When the game dies, `crash.txt` says why. It is in `%LOCALAPPDATA%\orrery\games\{{name}}` on Windows and in
  `~/.local/share/orrery/games/{{name}}` on Linux. `crash.orrp` beside it is the game that died:
  `--replay crash.orrp` plays it again up to the same tick, in the same version of the game. Ask your players for
  both files; nothing is sent by itself.
- Read your own files through `data_file` in `src/main.rs`, so they are found after packing too.
- `Cargo.toml` points at the engine folder. Update the two `path` values if you move the engine.
- The engine tutorial is in `docs/tutorial` of the engine folder.
