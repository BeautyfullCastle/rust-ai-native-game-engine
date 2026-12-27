# Files tab

A read-only list of the asset files of the open scene's project, in the editor's bottom panel.

## Which folder

The nearest folder at or above the scene file that has `orr.project.json` (up to 16 levels). Without
one, the folder of the scene file. A remote host's paths are not local files, so the tab shows one
line saying so instead. A connected game of your own that runs on this computer is listed (see below).

## What is listed

Scenes (`*.scene.yaml`, `*.scene.yml`, and other YAML files with a `schema: orr.scene/` line),
models, images, shaders, sounds, fonts and data files (JSON, YAML, TOML, RON and the engine's
`.orr*` documents). Other files are not listed. Dot folders, `target`, `node_modules`, symbolic
links and junctions are skipped.

The folder is scanned on a background thread when the scene changes and on **Refresh files**. It
does not watch for changes.

| Limit | Value |
|---|---|
| Listed files | 5,000 |
| Folder levels below the root | 8 |
| Directory entries looked at | 50,000 |
| PNG preview, file size | 16 MiB |
| PNG preview, image size | 16,777,216 pixels |

The tab shows a note when a scan limit is reached or something cannot be read.

## Installed models

A group at the top lists the models of installed packages with the `models` capability, as
`package / asset`. It is read from the package lock of the project that the model bindings name
(usually the folder of the scene), not by walking `.orr`. Listed assets are `.orrmodel` and `.glb`
files; packages with animation are left out, because a drop connects a model as static. Without
such a model there is no group, and in a Yard3D or HullYard scene the **Model** filter says to drop a `.glb`.

## Scenes of other games

Each scene (up to 8 MiB) is parsed against the types of every game in this build, as `scene.load`
does, plus the cheap rules of the terrain, navigation and mesh hosts. A larger scene is not checked
and stays listed.

- By default only scenes that this window can open are listed. **Other games' scenes (N)** shows
  the rest, each with a game name, or "cannot be read" with the first error when selected.
- Opening or dropping a scene of another game asks first. **Open in new window** starts this editor
  again with `--game <name> --scene <path>`. This window and its unsaved edits are not touched.
- Collect Dodge and Room Escape scenes open only as the entry scene of a project folder
  (`--collect-project`, `--room-project`).
- A terrain or navigation window stays on its own scene, so every other scene counts as elsewhere.

## Levels of a connected game

With `orr_editor --connect` to a game started with `--erp` on a loopback address, scenes are checked
against the types the game reports. The game opens only `*.scene.yaml` files directly in the folder of
its level. Another scene of the game is listed as "not a level" and does not open. If the editor cannot
read all types of the game, its levels are listed without the check. After **Reconnect** to a game with
other types the folder is scanned again.

```mermaid
flowchart LR
    tab[Files tab] -- scene path --> scan[scan thread]
    scan -- sorted list, installed models, games per scene --> tab
    tab -- selected PNG --> preview[preview thread]
    preview -- small RGBA copy --> tab
    tab -- double-clicked scene --> open[File > Open scene]
```

## Use

- Filter by part of a file name and by kind.
- Select a file to see its kind and size. PNG images also show a preview.
- **Copy path** copies the full path. **Show in File Explorer** selects the file (Windows only).
- Double-click a scene, or press **Open**, to open it through the same checks as
  **File > Open scene**.

## Drag a file into the viewport

In a Yard3D or HullYard scene a row can be dragged onto the 3D viewport. While it is dragged, the
file name and what a release would do (or why it cannot drop) are shown at the pointer.

| File | Release on | Result |
|---|---|---|
| Scene | anywhere in the viewport | The same as a double-click, with the same question. |
| Installed model or `.orrmodel` | an object (outlined) | The model is connected to it, like assigning in the Inspector. |
| Installed model or `.orrmodel` | the floor or nothing (marked) | A box is made there, as **+ 3D Box** does, and gets the model. |
| `.glb` that is not in **Installed models** | object or floor | The import dialog, then the same as a model (see below). |
| `.gltf` | | Refused: only a self-contained `.glb` is imported. |
| other | | Refused. |

- A model binding names an installed package asset, not a loose file. A loose `.orrmodel` must have
  the same bytes as one in an installed package with the `models` capability, else it is refused.
- Model bindings need a Yard3D or HullYard scene. They are kept in the same
  `<scene>.models.json` beside the scene, and the model follows the body in Edit and in Play.
- A model is a picture only: the collider stays as it is and the simulation never reads the model.
  A new box has a box collider, also in HullYard; no hull is built from the model.
- Bindings are opened (or created in memory) if needed. **Save model bindings** writes them.
- The floor is a flat box of at least 10 m half width and depth (at most 2 m half height), or the
  slab drawn as the ground. A smaller floor counts as an object. With no hit the box goes on the
  plane y = 0, or 10 m ahead.
- Dropping is refused in Play mode, on a read-only host, and while an edit, transaction, preview,
  dialog or unconfirmed edit is pending.
- A model released while the editor reads the scene again after an edit waits for it, at most two
  seconds.
- Escape, a release outside the viewport or a file that is gone changes nothing.
- If the model is refused after the new box was made, that box is deleted. Undo brings it back.

### Importing a dropped `.glb`

Needs a build with `package-manager` (in `full`) and a Yard3D or HullYard scene.

1. Drop a `.glb` from this list on an object or the floor. A `.glb` dragged in from outside the
   window (File Explorer) also works; the pointer position is unknown then, so it always gets a new
   box in the middle of the view.
2. Check the dialog: the package name (made from the file name, `model-<hash>` without Latin
   letters) and the license file (see below), then tick the rights acknowledgement.
3. **Import and place** runs the raw GLB package import into a temporary folder and installs that
   package into the project. The install copies the files into `.orr/packages`, so the temporary
   source is removed. Keep your `.glb` to import it again.

- Ignored or approximated items are listed in the dialog after placing.
- A model that is already installed with the same bytes is reused. A name taken by other content is
  refused: type another.
- On failure nothing is installed and the dialog shows why. When the model cannot be placed, the new
  package is taken out of the lock again (its stored files stay in the `.orr` cache).
- One import at a time.

### The license file

The importer needs a text file that is not empty (UTF-8, at most 1 MiB, not a link). It is copied
into the package. The editor does not read its terms and does not write one for you.

One is preselected only when it is clear: `<model>.license.txt`, or the only license file beside the
model. A license file is `LICENSE*`, `LICENCE*` or `COPYING*` without an extension or with `.txt` or
`.md`, or `*.license.txt`.

| Way | Detail |
|---|---|
| Click a found file | From the model's folder and its parents up to the project root (only its own folder when the model is outside), then from installed packages. At most 8 of each. |
| **Choose file...** | The Windows file dialog, on its own thread, one at a time. The editor window waits behind it. |
| Drop a file from File Explorer | `.txt`, `.md`, or a license name without an extension, while the dialog is asking. |
| Type the path | Relative paths start at the model's folder. |

Any change of the license file clears the rights acknowledgement. It is never preselected.

### Closing and other scenes

| While the dialog is | Close the window | Open another scene |
|---|---|---|
| Asking | Closes. Nothing was installed. | The dialog closes and says so. |
| Importing | Refused, see **Unsaved work details**. Close again after the import. | **File > Open scene** and **Save As** wait for the import. If an agent loads another scene, the new package is taken out again. |

### When a drop is refused

The reason is shown at the pointer and in the status line, and nothing changes: a remote or
read-only host, Play, a proposal preview, an open transaction, a running or unconfirmed edit, another
dialog, an import dialog or a running import, and a scene that is not Yard3D or HullYard.

### Undo

- On an object: one **model binding** undo. The scene is not edited.
- New box: one scene undo (Ctrl+Z) removes the box, so its model is no longer drawn, and redo brings
  both back. The scene and the bindings keep separate histories, so the unused binding entry stays in
  the bindings. **Model binding undo** or **Remove orphan model bindings** takes it out.

## Unsaved edits

When the scene has unsaved edits, accepting a scene path (**File > Open scene**, **New mesh
scene**, **Open mesh scene**, or a double-click in this tab) asks first:

| Choice | What happens |
|---|---|
| Save and open | Saves as Ctrl+S does, then opens. If the save fails, nothing opens and the edits stay. |
| Open without saving | Opens. The edits are lost and the old file is not written. |
| Cancel | Nothing changes. Escape and the window's close button do the same. |

A scene without a file cannot be saved this way: use **Save As** first. An attached remote host may
read the opened scene but keep saving to its own file; the title shows the file that host uses.

Enter chooses nothing. **Save As** never asks. Other unsaved work (terrain, mesh drafts, sidecars)
is not covered by this question: the existing checks still refuse, and the Files tab refuses while
**Unsaved work details** lists such work or a running task.

## Not included

Moving, renaming, deleting, import settings, and dragging into the 2D viewport or other scene types.
