# Runs every orr_editor test, gated and ignored ones included, and lists the failures.
# Writes and deletes only under target\acc (plus the normal cargo build output).
$env:ORR_REQUIRE_GPU = '1'; $env:WGPU_BACKEND = 'vulkan'
Set-Location (Split-Path $PSScriptRoot)
$b = '--profile', 'iterate', '--locked', '-j', '6'
$rt = "$PWD\target\acc"; Remove-Item -Recurse -Force $rt -ErrorAction SilentlyContinue; New-Item -ItemType Directory $rt | Out-Null
foreach ($x in 'orr_editor full orr_mesh_player orr_mesh_player', 'orr_sample room-animated-models room_escape room_escape',
        'orr_sample project arena arena', 'orr_sample input-actions arena arena_input') {
    $package, $feature, $bin, $copy = $x -split ' '
    cargo build @b -p $package --features $feature --bin $bin
    if ($LASTEXITCODE) { exit 1 }
    Copy-Item "target\iterate\$bin.exe" "$rt\$copy.exe"
}
$dirs = 'collect_controls_ui', 'collect_input_capture_ui', 'collect_input_map_authoring_ui', 'input_map_authoring',
    'inspector_view_asset_pick', 'view_ref_models', 'particle_preset_authoring_ui', 'particle_preset_preview_ui', 'particle_preset_timed_ui'
$failed = @()
foreach ($t in (Get-ChildItem crates\orr_editor\tests\*.rs).BaseName) {
    $src = Get-ChildItem "crates\orr_editor\tests\$t.rs", "crates\orr_editor\tests\$t\*.rs" -ErrorAction SilentlyContinue | Get-Content -Raw -Encoding UTF8
    $vars = [regex]::Matches("$src", '"(ORR_[A-Z0-9_]+)"') | ForEach-Object { $_.Groups[1].Value } | Sort-Object -Unique
    $i = 0
    foreach ($test in (cargo test @b -p orr_editor --features full --test $t -- --list --include-ignored) -match ': test$' -replace ': test$') {
        $d = "$rt\$t\$((++$i))"; New-Item -ItemType Directory $d | Out-Null
        $set = @()
        foreach ($v in $vars) {
            $value = switch -regex ($v) {
                '_ACCEPTANCE$' { '1'; break }
                '^ORR_WINDOWS_EXPORT_RUNTIME$' { if ($t -eq 'arena_collect_windows') { "$rt\arena.exe" } else { "$rt\room_escape.exe" }; break }
                '^ORR_(MESH_EXPORT|MESH_PLAY_INPUT)_RUNTIME$' { "$rt\orr_mesh_player.exe"; break }
                '^ORR_INPUT_MAP_ARENA_BIN$' { "$rt\arena_input.exe"; break }
                '^ORR_MESH_LIGHTING_EXPORT_OUTPUT$' { "$d\orr_mesh_lighting_capture_dir\export"; break }
                '^ORR_MESH_ART_IMPORT_OUTPUT$' { "$d\art.scene.yaml"; break }
                '(_SCENE|^ORR_NATIVE_EDITOR_ARTIFACT_DIR)$' { break }
                '(CAPTURE_DIR|EVIDENCE|_DIR|SHOTS|_FILE|_MAP|BUNDLE|(EXPORT|PACKAGE)\w*OUTPUT)$' { "$d\$($v.ToLower())" }
            }
            if ($value) { Set-Item "env:$v" $value; $set += $v }
            if ($value -and $dirs -contains $t -and $v -match '(EVIDENCE|_DIR)$') { New-Item -ItemType Directory $value | Out-Null }
        }
        cargo test @b -p orr_editor --features full --test $t -- --exact $test --include-ignored --nocapture
        if ($LASTEXITCODE) { $failed += "$t $test" }
        $set | ForEach-Object { Remove-Item "env:$_" }
    }
}
"failed: $($failed.Count)"
$failed
exit [int]($failed.Count -gt 0)
