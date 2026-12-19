# GlassDock in Rust

The dock that is released since 0.2.0. It was ported from a C# one, which was released up to 0.1.5 and is not in the public repository.

What it does:

- The settings window, updates, the problem report, starting with Windows
- The glass styles in dark and light, magnification, every wallpaper fit, the frosted look while a window lies behind
- Pins, groups and running apps from the user's own `settings.json`, their icons and running marks, kept up to date; badges
- Clicks, launching with the bounce, menus, labels, the built-in tiles; the dock by keyboard
- Dragging apps, tiles, files and the dock itself; flyouts for groups, folders and an app's windows; the tray's icons
- All four edges, other monitors, keeping the edge free, auto-hide, giving way to full-screen programs
- Widgets: what plays, volume, CPU, memory, network, AI usage, battery, mouse battery; the mixer, the player and the AI usage as flyouts
- Standing in for the taskbar: hiding it, the watchdog that brings it back, Win+number, Win+T, Win+B

How it works:

- One window without a redirection bitmap. Pictures are uploaded once; a frame sets offsets and scales on composition visuals, redraws the lens at the pill's two ends on the CPU, and DWM draws the rest.
- Pictures go through Windows' software device; `--gpu` uses the graphics driver instead, which costs about 50 MB and saves no work.
- Icons are drawn on a thread of their own, because shell objects can block.
- The app list follows the shell's window messages and, for windows on other virtual desktops, cloak events. Nothing is polled.
- The rules are the C# dock's: `AppIdentity`, `PackagedApps`, `AppsModel`, `StackIcon`, `LensRenderer`, `DockMetrics`. Unit tests cover the parts that need no screen.
- The picture's window lets clicks through; a second, invisible window over the pill takes them, so the room for magnified icons blocks nothing.
- Flyouts (`src/flyout.rs`) are one picture each on glass (`src/popup.rs`): the blurred backdrop, a tint and a shadow. A `Sheet` draws it and says what each part does. Only previews lie on Windows' plain acrylic, as live window pictures would be behind the glass.
- Menus (`src/app/menus.rs`) are sheets like the others, so nothing is Windows' own menu. Switching something leaves one open; pages such as the widgets open inside it. A menu over a flyout is a second window that it owns.
- Programs give their tray icons and badges to a window of the dock that poses as the taskbar (`src/tray.rs`), which passes everything on to Explorer.
- What widgets show is read on threads (`src/sampler.rs`) that run only while the widget is on the dock, and rest while it cannot be seen. `src/widgets.rs` draws them, `src/app/widgets.rs` says what clicks do.
- The settings window (`src/settings_window.rs`) has a thread of its own and talks to the dock by messages, so neither waits for the other. `src/pages.rs` says what is in it, `src/board.rs` draws it, and `src/preview.rs` shows the dock's glass on the wallpaper. Its glass is Windows' acrylic behind a frame that reaches over the whole window, so the buttons at its top are Windows' own.
- `build.rs` writes the icon, the manifest and the version into an object file itself, as the toolchain has no resource compiler.
- Zips are read and written by Windows' own `tar.exe`. Only a build made with `GLASSDOCK_PUBLISHED` set installs updates and starts with Windows.
- A panic counts as one more failure and the dock goes on (`src/crash.rs`); on other threads it gives the taskbar back and ends the program, and the watchdog starts it again.
- Compared with the C# dock file by file on 2026-12-19. Different on purpose: a row that is too long gets smaller instead of being cut off, an app's many windows are previewed in rows, the AI usage says when it was read, a new window's app bounces until it is there, and a visible taskbar is never put behind the windows.
- Seen working in daily use (2026-12-19): standing in for the taskbar, giving way to a full-screen game, Win+number, the mouse battery. Not checked one by one on the screen yet: badges, the tray's icons, the widgets with real sound and players, live window pictures, auto-hide, dropping files, typing a group's name.

## Measured (2026-12-19, the first prototype with 20 icons)

It drew through the graphics driver unless told `--warp`; now the software device is the default.

Pretend pointer sweeping over 20 icons at 144 Hz, RTX 4090, variants in turn. The C# side is a mock-up of the same size with the real `LiquidLensLayer` in software rendering, not the whole dock. CPU is in shares of one core.

On the screen, no game running, two runs of 5 s each. DWM took 2-4 % with neither shown.

| | Own CPU | DWM's CPU | Private memory | Working set | Slowest frame |
|---|---|---|---|---|---|
| C# (WPF, software) | 26-27 % | 26-27 % | 63-64 MB | 111 MB | 28 ms |
| Rust | 1.2 % | 20-25 % | 70-72 MB | 73 MB | 8-15 ms |
| Rust, `--warp` | 1.2 % | 22-26 % | 19-20 MB | 52 MB | 8-10 ms |

- DWM works no harder for Rust than for the C# dock, so the dock's own work is saved outright.
- `--warp` saves the graphics driver's memory and costs no CPU, as the device only uploads pictures. Its picture differs by rounding only, apart from a few outline pixels.
- "Slowest frame" is this program's own pace, not what the screen showed.
- The C# CPU is process time, the Rust CPU is cycles: process time counts in 15 ms steps and misses work this short. C# by cycles is 1.3-1.4 billion a second, about 40 % of a core at 3.4 GHz.
- The GPU's share is not comparable: its clock moved between 210 and 2535 MHz from one run to the next.

Over a full-screen game (Zenless Zone Zero, 46-77 % of the GPU while a dock was shown), three runs of 5 s each:

| | Own CPU | Private memory | Slowest frame | DWM's frames |
|---|---|---|---|---|
| C# (WPF, software) | 45-63 % | 62-63 MB | 15-29 ms | 144 a second |
| Rust | 2.1-2.2 % | 71-72 MB | 8 ms | 144 a second |
| Rust, `--warp` | 2.1 % | 19-20 MB | 8 ms | 144 a second |

- DWM kept up with the screen for all three, so at this load the C# dock is not slow either since it draws in software. A GPU that is full all the time was not tested.
- The game used 89-90 % of the GPU with nothing over it and 73-77 % with any of the three (C#'s first run, 46 %, began as the game came to the front). The likely reason is that a window over a full-screen game makes DWM compose it. No dock can avoid that except by staying hidden. The game's own frame rate was not measured.
- DWM's CPU jumped between 1 and 26 % for the same variant, so it says nothing here.

## Build

The toolchain (1.100.1, `x86_64-pc-windows-gnu`, no Visual Studio needed) is in `C:\GimojjiMan\Devs\rust`, not on the PATH:

```powershell
$env:RUSTUP_HOME='C:\GimojjiMan\Devs\rust\rustup'; $env:CARGO_HOME='C:\GimojjiMan\Devs\rust\cargo'; $env:PATH="$env:CARGO_HOME\bin;$env:PATH"
cargo build --release; cargo test
```

`build\publish-rust.ps1` packs a release. How to run it: see the top of `src/main.rs`.
