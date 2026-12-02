# SyllaslopOS Renaissance Roadmap

**Goal:** SyllaslopOS becomes comfortable enough to use as a primary operating system inside QEMU, while developing an identity no Linux desktop has.

---

## Product direction

### North star

SyllaslopOS should feel like:

- A small, coherent personal computer rather than a miniature Linux distribution.
- A desktop made by one opinionated team, not a collection of unrelated toolkits.
- Fast and legible on weak virtual hardware.
- Native-first, with its own application model and interaction language.
- Transparent about what the machine is doing without looking like a developer dashboard.
- Recoverable: an application crash should be inconvenient, not catastrophic.
- Distinctive after five seconds of use, even with no logo visible.

The intended first daily-driving environment is QEMU, not modern bare metal. Bare-metal support remains important, but AHCI, USB and UEFI should not delay making the VM experience excellent.

### Design principles

1. **Native before compatible.** Do not port Xorg, Wayland, YServer or a large Unix userland during Renaissance.
2. **Depth before application count.** Improving Files, Editor, Terminal, Settings and Paint is more valuable than adding ten shallow programs.
3. **Quiet personality.** Avoid glass dashboards, excessive blur, giant rounded cards and decorative animation. Personality should come from typography, window geometry, icons, sounds, cursor behaviour, names and small interaction details.
4. **Every operation should have a visible home.** Opening, saving, launching, connecting, crashing and restoring should all have consistent visual treatment.
5. **The shell and desktop are one system.** SyllaslopOS already has processes, pipes, windows and desktop-aware system calls. Its unique value is connecting those pieces instead of placing a graphical shell over an unrelated command line.

---

## Priority order

| Priority | Work | Reason |
|---|---|---|
| 1 | Widescreen and QEMU fullscreen profiles | Immediate daily-use improvement with limited architectural risk |
| 2 | Back buffer and atomic presentation | Required for smooth movement and resizing; prerequisite for the protocol |
| 3 | Dynamic window surfaces and resize protocol | Removes the most visible "demo OS" limitation |
| 4 | Safe file completion and crash recovery | Daily driving requires trust |
| 5 | New identity system | Makes Renaissance visibly distinct |
| 6 | Files, Editor, Terminal and Settings depth | Covers most normal sessions |
| 7 | Syllascope and session restoration | Reduces friction every time the OS starts |
| 8 | Patchbay | Creates the signature experience |
| 9 | Virtio-gpu dynamic resizing | Finishes QEMU integration after internal resizing is sound |
| 10 | Hardware expansion and compatibility | Valuable, but not before the native VM experience works |

> Note: back-buffered presentation (priority 2) is listed above the resize protocol (priority 3) because
> "present atomically" and "never expose uninitialised pixels" in the configure/ack protocol depend on it.

---

## Decision gates

Before coding the items in each gate, approve the decisions below.

### Gate 1: display target

| Profile | Guest resolution | Purpose |
|---|---|---|
| Compact | 1280×720 | CI, small laptops, low-memory testing |
| Default | 1600×900 | Main development and daily-use profile |
| Large | 1920×1080 | Full-HD monitors and screenshots |

- 1600×900 is the normal windowed interactive target.
- 1920×1080 is the fullscreen target on a 1080p monitor (1:1 pixels, no softening).
- 1024×768 is kept as a 4:3 regression profile only.
- 256 MiB RAM for all interactive QEMU targets. The boot tables already identity-map 0–256 MiB; do not exceed this without also changing `MAPPED_RAM` in `kernel/bootinfo.rs`.

### Gate 2: window behaviour

Approve before the configure/ack protocol issue:

- Eight-edge resizing.
- Configure/acknowledge handshake.
- Half and quarter screen snapping.
- True application fullscreen (no decorations).
- Dynamic surfaces rather than eight permanently reserved 640×480 buffers.

### Gate 3: identity direction

Pick exactly one before redrawing anything, then lock palette, typography, window metrics and icon rules in `kernel/desktop/theme.rs`.

1. **Printed instrument** *(recommended)* — warm paper surfaces, dark engraved lines, saturated signal colours and mechanical controls.
2. **Night workshop** — deep blue-black workspace, pale mineral panels, amber focus and restrained luminous details.
3. **Technical garden** — muted green and stone surfaces, botanical procedural wallpaper and precise black typography.

Also decide: does 1080p ship with a 1x/2x text scale in 0.5 Settings, or stay screenshots-only until 0.7?

### Gate 4: signature feature

Approve Patchbay as the original flagship application and Syllascope as the universal command surface.

---

## 0.4 Renaissance: room to breathe

**Goal:** make the desktop look and behave like a serious VM operating system.

| Deliverable | Acceptance criterion | Issue |
|---|---|---|
| Widescreen profiles | 1280×720, 1600×900 and 1920×1080 boot | #10, #12 |
| QEMU fullscreen | One command starts the 1600×900 fullscreen environment | #10 |
| 256M RAM default | Interactive targets use 256M; CI stays on 128M | #13 |
| Back-buffered presentation | Window movement and overlap show no incomplete frames | #17 |
| Responsive shell | Dock, wallpaper, menus and notifications work at every tested resolution | #16 |
| Dynamic surfaces | Win surfaces are sized to their content, not a fixed 640×480 | #11 |
| Window resizing | Every edge and corner works; apps receive configure events | #20 |
| Maximise and snapping | Applications use the complete intended work area; keyboard fallbacks for QEMU | #14, #19 |
| Storage safety | Closing or crashing a writer does not silently lose completed writes | #18 |
| Visual identity | New palette, cursors, procedural wallpaper and original icon family | #15 (Gate 3) |
| CI display scenarios | Screendump + serial assertions at 720p, 900p and 4:3 regression | #15 |

**Release rule:** do not add major new applications during this milestone.

### Explicit non-goals for 0.4

- Porting Xorg, Wayland, YServer, GTK or Qt.
- Adding more shallow demonstration applications.
- Copying macOS, Windows 11, BeOS or Syllable pixel for pixel.
- Making blur, transparency or animation the visual identity.
- Replacing working subsystems solely to make the architecture fashionable.
- Promising modern bare-metal laptop support.
- Full POSIX compatibility.
- A package manager before the application bundle format is stable.
- Dynamic QEMU host resizing before native application resizing works.
- The Recorder (cut to post-1.0).

---

## 0.5 Habitat: comfortable every day

**Goal:** remove the recurring annoyances that make users return to the host OS.

| Area | Deliverables |
|---|---|
| Session | Named rooms (Writing / System / Media / Scratch), session save and restore, recent documents |
| Files | Rename, move, copy progress, safe delete, list/details views, path field |
| Editor | Selection, undo/redo, search, replace, multiple documents and recovery file |
| Terminal | History, completion, quoting, variables, scripts and improved scrollback |
| Tools | ls, mv, rm, mkdir, grep, head, tail, less, find, df, ps, kill |
| Settings | Display (integer 1x/2x text scale if 1080p ships here), appearance, keyboard, pointer, sound, network, startup, system information |
| Desktop | Syllascope (Super+Space), notification centre, clipboard shelf (20 items, pin, clear-all, private mode) |
| UI kit | Shared controls, focus order, keyboard navigation and consistent dialogs |

**Release rule:** Files, Editor, Terminal and Settings must feel complete before Paint or media features expand.

---

## 0.6 Patchbay: the recognisable release

**Goal:** ship the feature people associate specifically with SyllaslopOS.

Patchbay visualises programs, files, pipes and desktop actions as connectable objects. It represents actual OS resources, not a generic node editor.

**Examples:** connect sysinfo to a live text view; connect a command's output to a notification; connect a log stream to both a file and a terminal; drop a text file onto `upper`, then route the result into Editor; save a useful graph as a reusable workflow.

| Deliverable | Acceptance criterion |
|---|---|
| Patchbay | Builds and runs saved text-stream workflows |
| Desktop actions | Windows, files and notifications can participate in workflows |
| Trace mode | Any native program can be inspected without opening System Monitor |
| Crash capsules | Faulted applications can be restarted with a readable report |
| Action registry | Applications expose named actions to Syllascope and Patchbay |
| Workflow files | Workflows can be opened from Files and shared as ordinary files |

**First version scope:** commands and native programs as source nodes; files as input or output nodes; text streams; Terminal, Editor, notification and file destinations; start/stop/restart controls; visible exit status and crashes; saving and reopening graphs.

**Out of scope for first version:** arbitrary binary media graphs, remote systems, a programming language, complex conditionals, background automation without clear user consent.

---

## 0.7 Horizon: adaptive VM platform

**Goal:** make the guest behave naturally inside modern QEMU.

- Virtio-gpu 2D driver with scanout, transfer and display-change events.
- Dynamic host-window resolution changes.
- Display scale settings (if not shipped in 0.5).
- Shared application surfaces.
- More efficient compositing and row copies.
- Application bundle format with metadata, icons and declared actions.
- Clean user-mode interfaces for networking and audio.
- Optional virtio input and storage.
- Suspend-like session snapshot integration where QEMU permits it.

---

## 1.0 Independent

**Goal:** establish a stable native platform.

Required qualities:

- No known routine file-loss path.
- Stable application and window protocol.
- Recoverable desktop server failures.
- Installation or disk-image update mechanism.
- UEFI boot path.
- USB keyboard and mouse.
- AHCI or virtio block storage.
- Network configuration and diagnostic UI.
- Documented native application SDK.
- Reliable upgrade and rollback.
- Accessibility pass for keyboard-only operation, high contrast and text scaling.

X11, Wayland or YServer experiments may begin after the native application protocol and Rust runtime are stable. They remain optional compatibility layers, not the foundation.

---

## Risks and controls

| Risk | Control |
|---|---|
| Large surfaces exhaust the memory pool | Dynamic allocation, explicit limits, 256M development profile, dirty-region presentation |
| Live resizing causes excessive redraws | Coalesce configure events; allow outline resizing for expensive apps |
| Identity work becomes cosmetic churn | Lock palette, typography, metrics and icon rules before redrawing each app |
| Patchbay becomes a generic visual programming project | Limit the first release to real OS processes, files, pipes and actions |
| Daily-use work is delayed by kernel rewrites | Change kernel architecture only where a release feature depends on it |
| Fixed-resolution work is discarded by virtio-gpu | Keep framebuffer dimensions and compositor interfaces device-independent |
| Session restoration reopens broken programs forever | Safe mode, per-application restore control, crash-loop detection |
| Super-key bindings never reach the guest | Every Super binding has a Ctrl+Alt fallback; keyboard-grab behaviour is documented |
| 1080p fullscreen is blurry on the development machine | Use `run-fullscreen-1080` only on a 1920×1080 monitor; use `-900` elsewhere |

---

## 0.4 success metrics

Renaissance is successful when:

1. A user can launch one command and enter a 1600×900 fullscreen desktop.
2. Files, Editor and Terminal can be placed side by side and resized without corruption or flashing.
3. Maximising a program is useful rather than stretching a 640×480 surface.
4. A crash leaves the desktop alive and offers a restart.
5. Routine file editing survives application termination.
6. CI tests 720p, 900p and at least one 4:3 compatibility mode.
7. A screenshot is immediately recognisable as SyllaslopOS.
8. The OS remains responsive with two active applications on the standard QEMU profile.

> Metrics 5 and 6 from earlier drafts (session restore, Patchbay demo) have been moved to 0.5 and 0.6
> respectively, so this release can actually be marked done.
