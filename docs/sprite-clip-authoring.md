# Optional sprite clip authoring

> **main 상태 (2026-12-19, #563 §5):** `archive/su/sprite-clip-authoring-validation`에서 코어·패널·`orr_sprite_clip`·시험을 다시 가져왔습니다. 리눅스 컨테이너에서 라이브러리 시험 15개, 패널 위젯 시험 6개, 기능 경계 시험 1개, kittest 헤드리스 작성→설치→할당→재열기→Frame 시험 1개가 통과합니다. GPU·내보내기 시험(ignored)과 보관본의 `tools/check-sprite-clip-authoring.sh`·호스티드 워크플로는 가져오지 않았습니다. 저장(Save As)은 리눅스 전용이며 다른 플랫폼은 실패로 닫힙니다. `full` 기능에는 넣지 않았습니다.

Build the explicit `orr_editor/sprite-clip-editor` feature to expose `orr_sprite_clip PROJECT PACKAGE DOCUMENT CLIP NEW_VERSION`. Default editor/runtime behavior is unchanged.

The standalone tool opens an already installed dependency-free sprite package. It uses the compiled sprite capability, project verification and hash-checked asset reads, then the existing PNG decoder. It never installs a package or changes the project lock. Package scope is one sprite document, its PNG atlas, LICENSE.txt and optional same-stem RGBA bytes.

Edit ordered frames, positive integer millisecond durations and Loop/Once. Apply commits a valid draft atomically; failed drafts retain the previous document. Undo/Redo is bounded to 32 entries. Save As requires a strictly newer stable version and a new absolute destination. Atlas, region IDs, other clips and license bytes are preserved. Installing the new version and assigning it in a saved scene remain explicit separate steps.

Filesystem publication is currently Linux-only. Unsupported platforms fail closed; no overwriting rename fallback is used. The Linux writer rejects unsafe ancestry, symlinks, traversal and existing destinations; private staging and atomic no-replace publication protect other users. Malicious same-user/root mutation is outside its guarantee. Interrupted writes may retain a private stage; failures after publication report `published=true`. Never delete a destination or leftover stage automatically to retry.

Registration reuses the locked rustix 1.1.5 dependency with Linux fs/process features and existing sha2. Writer fault hooks compile only into library tests. Widget integration tests import the public panel and use real pointer/key actions.

## What runs on main today

Local commands (Linux, release, no GPU needed):

```
cargo test --release --locked -p orr_editor --features sprite-clip-editor --lib sprite_clip
cargo test --release --locked -p orr_editor --features sprite-clip-editor \
  --test sprite_clip_panel --test sprite_clip_feature_boundary --test sprite_clip_workflow --bin orr_sprite_clip
```

| Scope | Test | State on main |
|---|---|---|
| Core, history, Linux writer | `--lib sprite_clip_authoring::tests` (15) | passes |
| Panel widgets, Save As, PNG admission | `tests/sprite_clip_panel.rs` (6) | passes |
| Feature-off boundary | `tests/sprite_clip_feature_boundary.rs` (1) | passes |
| Headless author → install → Assign → save/reopen → Play/Frame trace | `authored_package_widgets_install_assign_reopen_and_native_frames` | passes (kittest, no GPU) |
| Production eframe App GPU controls | `orr_sprite_clip` bin `production_app_controls_render_edit_and_save_admitted_package` | `#[ignore]`, not run on main |
| Composed EditorApp GPU pixels and source-hidden read-only export | `authored_clip_composed_gpu_and_source_hidden_readonly_export` | `#[ignore]`, not run on main |

The headless Play/Frame test checks authoritative frame regions per tick (including the Once hold) through the editor state; it does not render pixels. GPU captures, exported Arena runtime captures and export inventories are covered only by the two ignored tests, which need a GPU (`ORR_REQUIRE_GPU=1`) and pinned runtime/exporter binaries and have not been run on main. Placeholder atlas fixtures prove byte preservation only.

## Explicit workflow

Build with `cargo build --release --locked -p orr_editor --features sprite-clip-editor --bin orr_sprite_clip`, then run `orr_sprite_clip PROJECT sample-sprites sprites.json walk 1.0.1` against a verified installed package. The window displays authoring controls; it does not currently provide an atlas-image preview. Save As publishes a new package directory without changing the project's active lock. Explicitly install that directory, assign its clip through Sprite bindings, save/reopen the sidecar, and validate Play/Frame behavior before export.

## Archived validation design (not on main)

The archive tag `archive/su/sprite-clip-authoring-validation` also holds a dedicated gate script `tools/check-sprite-clip-authoring.sh` and a hosted CI workflow. Neither was brought to main, and neither path exists here. That design required exact ordinary and ignored test inventories, ran every ignored GPU acceptance explicitly, checked atlas-region pixels in the composed EditorApp framebuffer and in original/exported Arena runtime captures, and required pinned runtime/exporter hashes, read-only exported trees, namespace-hidden source paths and before/after byte/mode/lock inventories. Treat it as the completion bar still outstanding, not as a gate you can run from main. Restoring it is out of scope for #616.
