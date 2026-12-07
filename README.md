# evercold-benchmark-freecam

A free camera for the **FINAL FANTASY XIV: Evercold (8.0) benchmark**.

The benchmark is 100% pre-baked cutscene: there is no player character, no `/gpose`,
and the camera is driven straight by the cutscene director. The in-game camera
functions that normal freecam plugins hook are never called here (verified: zero
calls). This project hooks the render layer instead and substitutes its own view
matrix, which gives you a fly camera inside the benchmark scenes — plus a pause
that freezes the scene while the camera keeps moving, so you can frame shots.

## Features

- Fly camera with position smoothing (no jitter when strafing)
- Automatic scene-change handling: when the benchmark cuts to a new scene, the new
  render camera is picked up within ~2s and the free camera re-initializes itself
- FOV zoom (runtime-adaptive: writes the engine FoV or scales the projection matrix,
  whichever the build responds to)
- Pause that freezes game logic time (rendering and camera controls keep working)
- Mouse wheel adjusts movement speed, shown live on the OSD
- On-screen status overlay (F1), semi-transparent, click-through
- Two ways to load: `dinput8.dll` proxy (fully automatic) or `inject.exe`

## Controls

| Key | Action |
| --- | --- |
| `Home` | Toggle free camera (also toggles pause) |
| `W` `A` `S` `D` | Move |
| `Space` / `Ctrl` | Up / down |
| `Shift` (hold) | 4x speed |
| Mouse right button (drag) | Look around |
| `Z` / `X` | Narrow / widen FOV |
| `R` | Reset FOV |
| `P` | Pause / resume |
| Mouse wheel | Move speed |
| `F1` | Toggle OSD |

## Install

### Automatic (`dinput8.dll` proxy)

`ffxiv_dx11.exe` imports `DINPUT8.dll` (by name only), so copying the DLL next to it
is enough:

```
<benchmark>\game\dinput8.dll   <- evercold_freecam.dll
```

All `dinput8` exports are forwarded to `C:\Windows\System32\dinput8.dll`.
Start the benchmark normally; the log is written to `<benchmark>\game\freecam.log`.

Do not use `version.dll` — the benchmark does not import it.

### Manual injection

Start the benchmark, wait until `ffxiv_dx11.exe` is running, then run:

```
inject.exe
```

`inject.exe` looks for `ffxiv_dx11.exe` and loads `evercold_freecam.dll` from its own
directory. Useful when you do not want to touch the benchmark install.

## Build

Requires Rust (MSVC toolchain) and Visual Studio Build Tools:

```bat
build.bat
```

Outputs `target\release\evercold_freecam.dll` and `target\release\inject.exe`.
`build.bat` locates MSVC through `vswhere`; alternatively run it from an
"x64 Native Tools Command Prompt".

## How it works

1. Pattern-scan `RenderCamera::LoadMatrix` (`E8 ?? ?? ?? ?? 48 8B 17 48 8D 4D E0`) and
   inline-hook it (13-byte prologue copy + `jmp` trampoline).
2. Track every `RenderCamera*` passed to `LoadMatrix` together with a call counter and
   last-seen timestamp. The main camera is the non-ortho camera whose aspect ratio
   matches the screen — cameras seen in the last 500 ms only, so freed cameras from
   previous scenes are never dereferenced.
3. Each frame, replace the view matrix for the main camera only, and sync
   `RenderCamera::Origin`.
4. Pause writes `Framework::FrameDeltaTimeOverride = 1e-6` and
   `PauseFrameTicksCounter = 1`; the render loop keeps running, so the camera stays
   interactive.
5. FOV: first frame writes the engine `FoV` field and probes whether the projection
   matrix follows; if not, it falls back to scaling the projection matrix directly.
6. In proxy mode, all `dinput8` exports are forwarded to the system DLL and the
   worker threads are started from `DllMain`.

## Known limitations

- Built and tested only against the 8.0 (Evercold) benchmark. A game/benchmark update
  can invalidate the signatures and the struct offsets.
- Keys are read with `GetAsyncKeyState`. On some systems/input setups, holding a
  letter and then pressing `Shift`, or combining several movement keys, can be
  swallowed by the OS/IME layer. Raw Input and low-level keyboard hooks were tried
  and did not help on the test machine.
- Audio keeps playing while paused.
- `Pause` freezes the whole game logic clock, including any decorative NPC animation
  in the scene.

## Warning

This is for the **benchmark tool only**. Do not place this DLL next to the real game
client (`ffxiv_dx11.exe` in the game installation). It hooks render internals and
will break the live client.

## License

MIT
