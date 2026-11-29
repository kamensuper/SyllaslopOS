# Syllaslop Desktop

Syllaslop Desktop is a small windowed environment that boots from the
"Syllaslop Desktop" GRUB entry (the `desktop` kernel argument). It follows
the design of [Syllable Desktop](https://syllable.metaproject.frl/pages/about.html)
and its AtheOS ancestor, rebuilt in freestanding Rust on the current kernel.
SLC remains the default boot and the recovery path.

## What carries over from Syllable

| Syllable idea | Here |
| --- | --- |
| One appserver owns the screen and every window and routes input | `desktop/server.rs` keeps the window stack, focus, pointer and damage, and delivers typed key, pointer and click messages |
| Swappable window decorators | The `Decorator` trait lays out, hit-tests and draws frames. `Classic` (bevelled tab, close box on the left) is the default |
| The Dock: launcher, task list, plugins | `desktop/dock.rs`: the launcher menu, one task button per window and a CMOS clock plugin |
| Menus belong to their window, not a global bar | No global menu bar; the launcher drops down from the Dock |
| Text console emulation as an extra inside the GUI | The Terminal window hosts the unchanged SLC console state machine |
| A small, consistent set of native programs | Terminal, System Monitor and About share one look and one message contract |
| Fast and responsive on modest hardware | No heap, bounded buffers, repaint only damaged rectangles, input coalesced per frame |

## Programs

| Program | Behavior |
| --- | --- |
| Terminal | The full SLC console: commands, completion, history, help, themes and zoom. Its output is mirrored on COM1 as in SLC |
| System Monitor | Tabs that run `sysinfo`, `cpu`, `memory` and `devices` in a private console. Click a tab, or use Left, Right and Tab |
| About Syllaslop | Version and credits |

The Terminal's `theme` command also restyles the desktop's title bars,
launcher and selections.

## Controls

| Input | Action |
| --- | --- |
| Left click on the launcher, or Ctrl+Esc / Windows key | Open or close the launcher menu |
| Up, Down, Enter, Esc in the menu | Choose a program, Reboot or Halt |
| Click a window | Focus and raise it |
| Drag a title bar | Move the window inside the area below the Dock |
| Click the close box | Close the window. Reopening the Terminal keeps its history |
| Click a Dock task button | Raise that window |
| Alt+Tab, Alt+F4 | Bring the next window forward, close the focused one |
| COM1 | Always drives the Terminal, opening it if needed |

Window events are logged on COM1 as `SLC DESKTOP open terminal`,
`SLC DESKTOP focus monitor`, `SLC DESKTOP menu open` and so on.

## Structure

| File | Role |
| --- | --- |
| `kernel/desktop/mod.rs` | Run loop: polls i8042 and COM1, dispatches, mirrors the Terminal, repaints damage |
| `kernel/desktop/server.rs` | The appserver: stack, focus, drag, menu, damage list, back-to-front paint |
| `kernel/desktop/decorator.rs` | `Decorator` trait and the `Classic` decorator |
| `kernel/desktop/dock.rs` | Dock layout, launcher menu entries and drawing |
| `kernel/desktop/apps.rs` | Terminal, System Monitor and About |
| `kernel/desktop/canvas.rs` | `Surface` (implemented by the framebuffer), the clipping `Painter`, palette, backdrop and pointer |
| `kernel/input.rs` | PS/2 mouse packets on the i8042 auxiliary port, desktop key chords |
| `kernel/rtc.rs` | CMOS clock for the Dock |

Every drawing call goes through a `Painter` whose clip is the damaged
rectangle, and text uses `Framebuffer::text_clipped`, so a partial repaint
never writes outside its damage. The scene is painted back to front:
backdrop, windows from the bottom of the stack, the Dock and its menu,
then the pointer. A host test records every write of a paint and checks
it stays inside the clip.

## Limits

Input is polled because there are no device IRQs yet. The pointer is a
PS/2 mouse; there is no USB HID or absolute tablet. Each program has at
most one window, windows cannot be resized, and programs run inside the
kernel rather than as isolated processes. The Dock clock shows the CMOS
time, usually UTC in a VM. When IRQs, IPC and processes exist, the
appserver can move out of the kernel and serve programs over messages, as
Syllable's does.

## Verification

```sh
make test-host
make test-desktop
make run-desktop
```

`make test-desktop` boots the desktop ISO in QEMU, types into the
Terminal over PS/2 and COM1, opens System Monitor from the launcher with
the keyboard, switches focus with Alt+Tab, opens About with the mouse,
drags it by its title bar, closes it with its close box and captures each
step to `build/screens-desktop/`. `make test-console` runs it as well.
