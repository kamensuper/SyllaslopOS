# Syllaslop Desktop

Syllaslop Desktop is a windowed environment that boots from the
"Syllaslop Desktop" GRUB entry (the `desktop` kernel argument). It follows
the design and the early-2000s look of
[Syllable Desktop](https://syllable.metaproject.frl/pages/about.html) and its
AtheOS ancestor, rebuilt in freestanding Rust on the current kernel. SLC
remains the default boot and the recovery path.

## What carries over from Syllable

| Syllable idea | Here |
| --- | --- |
| One appserver owns the screen and every window and routes input | `desktop/server.rs` keeps the window stack, focus, pointer and damage, and delivers typed key, pointer and click messages |
| Swappable window decorators | The `Decorator` trait lays out, hit-tests and draws frames. `Classic` has a gradient title bar, close on the left, minimise and zoom on the right |
| The Dock: launcher, task list, plugins | `desktop/dock.rs`: the launcher menu, a task button per window and a tray clock |
| Menus belong to their window, not a global bar | No global menu bar; the launcher drops down from the Dock |
| Text console emulation as an extra inside the GUI | The Terminal window hosts the unchanged SLC console state machine |
| A small, consistent set of native programs | Six programs share one widget kit and one message contract |
| Fast and responsive on modest hardware | No heap, bounded buffers, repaint only damaged rectangles, input coalesced per frame |

## Look

The shared colour roles, window metrics and the rounded-box shape live in
`desktop/theme.rs`, and the decorator, the Dock and the menus all draw
with them. Windows use the Meridian decorator: a 3-pixel frame, a title
bar in the scheme's colours with the title centred, rounded close,
minimise and zoom controls, and a quieter, desaturated look when a window
is in the background. Program icons are Tango artwork baked at 16 and 32
pixels (see `docs/ASSETS.md`). Interface text is DejaVu Sans at 12 px,
regular and bold, baked into anti-aliased glyphs (`desktop/sans.rs`); text
that does not fit ends in an ellipsis. The Terminal, the Editor's text and
Wander's address field stay monospace because they are laid out in
character columns. Etched group boxes, radio buttons and push
buttons come from `desktop/canvas.rs`. Text over gradients is drawn
one scanline at a time against the colour really behind it, so the
anti-aliased edges stay clean.

Three window schemes follow the console themes: Syllable Blue
(`graphite`), BeOS Amber (`ember`) and Photon Grey (`mono`).

Wallpapers: three gradients (Deep Ocean, Dusk, Classic Teal), three
bundled photographs (Orion Nebula, the default; High Tatras; Boundary
Waters; sources and licences in `docs/ASSETS.md`), a custom two-colour
background, or any PNG, JPEG or PPM picture set from the Image Viewer (`/bin/view`). Photos and
pictures are scaled with Fill, Fit, Stretch, Center or Tile
(`desktop/photo.rs`). All choices persist in `/Settings/desktop.cfg`, and a
picture's path in `/Settings/wallpaper.txt`.

The Dock is smoked glass: each pixel is the wallpaper behind it, tinted,
with a sheen and a bright rim facing the desktop (windows never pass
under it, so nothing else can be there). The launcher shows the Syllaslop
planet and wordmark; open windows get glass tiles, the focused one lit
and marked with a wide accent pip, the others with a dot; the clock sits
in a recessed amber well. The Dock can sit at the top or the bottom.

## Programs

| Program | Behavior |
| --- | --- |
| Terminal | The full SLC console: commands, completion, history, help, themes and zoom. Its output is mirrored on COM1 as in SLC |
| System Monitor | `/bin/monitor`, a ring-3 program: System, Processor, Memory and Devices tabs showing the console's sysinfo, cpu, memory and devices reports (the SYSINFO call), refreshed every 2 s; Left / Right / Tab or a click switch tabs. Each launch is its own process |
| Calculator | `/bin/calc`, a ring-3 program: integer expressions with `+ - * / %` and parentheses, the expression above its result, keys or buttons. A digit after a result starts over; an operator carries it on. Each launch starts another one |
| Clock | `/bin/clock`, a ring-3 program: an anti-aliased dial with a second hand, the digital time, the date and zone, three world clocks. Each launch starts another one |
| Appearance | Window scheme (runs the Terminal's `theme` command) and desktop background |
| About Syllaslop | `/bin/about`, a ring-3 program: emblem, name, version (SYSINFO 4); OK, Enter or Escape closes it |
| Files | `/bin/files`, a ring-3 program: Places, the folder as a list with smooth-drawn icons, sizes and kinds, Up / New Folder (or n) / New File / Delete, free space; Enter or clicking the selection opens it: folders in place, other files through the OPEN_DOC call (pictures in `/bin/view`, text in `/bin/edit`, pages in Wander, WAV in Media). Each launch is its own process |
| Text Editor | `/bin/edit`, a ring-3 program: one file up to 128 KiB, line numbers, current line highlighted; Save (F2), Save As (Ctrl+S) and Open (Ctrl+O) through a folder list in the window; Ctrl+C / Ctrl+X copy or cut the cursor's line and Ctrl+V pastes through the desktop clipboard. Each launch, and each text file opened from Files, is its own process |
| Media Player | WAV (8/16/24/32-bit PCM and 32-bit float) and 4-channel ProTracker MOD over AC'97, with visualizers, skins, playlist, repeat and shuffle |
| Wander | The web browser: HTTP/1.0 and HTTPS (TLS 1.3, certificates checked against Mozilla's roots), a CSS subset, tiny JS, inline PNG images, `about:` and `file://` pages |
| Image Viewer | `/bin/view`, a ring-3 program (the kernel's codecs built in): PNG, baseline JPEG and binary PPM; Fit (box-filtered) or 1:1 with arrow keys or drag to pan; Open lists a folder's pictures (o); Set as Wallpaper (w) uses the WALLPAPER call. Each launch, and each picture opened from Files, is its own process |

## Controls

| Input | Action |
| --- | --- |
| Left click on the launcher, or Ctrl+Esc / Windows key | Open or close the launcher menu |
| Up, Down, Enter, Esc in the menu | Choose a program, Restart or Shut Down |
| Click a desktop icon, then click it again | Select it, then open its program |
| Click a window | Focus and raise it |
| Drag a title bar | Move the window inside the area below the Dock |
| Drag the dotted corner grip | Resize the window, no smaller than its program's preferred size |
| Title bar buttons | Close (left), minimise and zoom (right). Zoom again to restore |
| Click a Dock task button | Raise that window, restore it if minimised, or minimise it if it is already in front |
| Alt+Tab, Alt+F4 | Bring the next window forward, close the focused one |
| COM1 | Always drives the Terminal, opening it if needed |

Window events are logged on COM1 as `SLC DESKTOP open terminal`,
`SLC DESKTOP focus monitor`, `SLC DESKTOP hide clock`,
`SLC DESKTOP zoom about`, `SLC DESKTOP menu open` and so on.

## Structure

| File | Role |
| --- | --- |
| `kernel/desktop/mod.rs` | Run loop: polls i8042 and COM1, dispatches, mirrors the Terminal, repaints damage |
| `kernel/desktop/server.rs` | The appserver: stack, focus, minimise, zoom, drag, menu, desktop icons, damage list, back-to-front paint |
| `kernel/desktop/theme.rs` | Design tokens: colour roles, metrics, the rounded box |
| `kernel/desktop/decorator.rs` | `Decorator` trait and the `Meridian` decorator, with its resize grip |
| `kernel/desktop/dock.rs` | Dock layout, launcher menu entries and drawing |
| `kernel/desktop/apps.rs` | Program list and placement, Terminal and System Monitor |
| `kernel/desktop/accessories.rs` | Appearance and About |
| `kernel/desktop/icons.rs` | Baked bitmap icons, the drawn emblem, and the desktop icon column |
| `kernel/desktop/canvas.rs` | `Surface`, the clipping `Painter`, the widget kit, schemes, wallpapers, emblem and pointer |
| `kernel/desktop/photo.rs` | Baked 256-colour photos and RGB pictures, mapped onto any screen with five scale modes |
| `kernel/desktop/sans.rs` | The proportional interface font: measuring, ellipsis fitting, blended drawing |
| `kernel/desktop/viewer.rs` | Picture decoding for the wallpaper (and Wander's buffers); the Image Viewer is `/bin/view` |
| `kernel/codec/` | DEFLATE/zlib and PNG decoding into caller buffers (no allocator) |
| `kernel/input.rs` | PS/2 mouse packets on the i8042 auxiliary port, desktop key chords |
| `kernel/rtc.rs` | CMOS clock for the Dock and Clock |

Every drawing call goes through a `Painter` whose clip is the damaged
rectangle, and text uses `Framebuffer::text_clipped`, so a partial repaint
never writes outside its damage. The scene is painted back to front:
wallpaper, desktop icons, windows from the bottom of the stack, the Dock
and its menu, then the pointer. A host test records every write of a
paint with all programs open and checks it stays inside the clip.

## Limits

Input is polled because there are no device IRQs yet. The pointer is a
PS/2 mouse; there is no USB HID or absolute tablet. Each program has at
most one window, windows only grow beyond their preferred size, and programs run inside the
kernel rather than as isolated processes. The clocks show the CMOS time,
usually UTC in a VM. The Image Viewer keeps pictures up to 1024x768
(larger ones are reduced while decoding by keeping every k-th pixel),
reads files up to 4 MiB and does not decode interlaced PNGs or
progressive JPEGs. When IRQs, IPC and processes exist, the appserver can move out of
the kernel and serve programs over messages, as Syllable's does.

## Verification

```sh
make test-host
make test-desktop
make run-desktop
```

`make test-desktop` boots the desktop ISO in QEMU, types into the
Terminal over PS/2 and COM1, opens System Monitor from the launcher with
the keyboard, switches focus with Alt+Tab, opens About with the mouse,
drags it by its title bar, zooms and restores it, closes it with its close
box, then opens Calculator (and computes `6*7`), Clock and Appearance. It
captures each step to `build/screens-desktop/`. `make test-console` runs it
as well.

On pull requests, CI uploads the screenshots named in
`tools/ci-screens.txt` to a temporary image host and lists the links as
check-run notices (`tools/screens.py`). Empty that file to turn this off.

HTTPS limits: TLS 1.3 only (no TLS 1.2 fallback), X25519 key exchange
only, no HelloRetryRequest, no OCSP/CRL revocation checks, host names
from the certificate's SAN only (no IP-address sites). AES-GCM uses a
table-based AES that is not hardened against cache timing, so
ChaCha20-Poly1305 is preferred. Keys come from RDSEED/RDRAND when the CPU
exposes them, otherwise from timing jitter only (QEMU's default CPU model
hides RDRAND). Certificate dates are checked against the CMOS clock, so a
wrong clock makes valid sites fail.
