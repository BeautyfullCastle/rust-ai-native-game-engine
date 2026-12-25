# Files tab

A read-only list of the asset files of the open scene's project, in the editor's bottom panel.

## Which folder

The nearest folder at or above the scene file that has `orr.project.json` (up to 16 levels). Without
one, the folder of the scene file. A remote host's paths are not local files, so the tab shows one
line saying so instead.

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

```mermaid
flowchart LR
    tab[Files tab] -- scene path --> scan[scan thread]
    scan -- sorted list --> tab
    tab -- selected PNG --> preview[preview thread]
    preview -- small RGBA copy --> tab
    tab -- double-clicked scene --> open[File > Open scene]
```

## Use

- Filter by part of a file name and by kind.
- Select a file to see its kind and size. PNG images also show a preview.
- **Copy path** copies the full path. **Show in File Explorer** selects the file (Windows only).
- Double-click a scene to open it through the same checks as **File > Open scene**.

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

Moving, renaming, deleting, drag and drop, and import settings.
