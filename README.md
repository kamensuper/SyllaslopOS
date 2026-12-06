# SyllaslopOS

An independent x86-64 hobby OS, successor to Slopix. Syllaslop Console
(`slc`) opens at boot. It provides a graphical command prompt, searchable
help, command history, and views of the running system. The Syllaslop
Desktop boot entry starts a windowed desktop in the spirit of Syllable.

## Build and run

Use an x86-64 Linux host with [rustup](https://rustup.rs/). The repository
selects Rust 1.85.1 and the `x86_64-unknown-none` target (the kernel);
ring-3 programs use the host's `x86_64-unknown-linux-gnu` core, no_std.

```sh
sudo apt install binutils make grub-common grub-pc-bin xorriso qemu-system-x86 qemu-system-gui python3
rustup show
make -j
make run
```

On Fedora, install `binutils make grub2-tools grub2-tools-extra grub2-pc-modules
xorriso qemu-system-x86-core qemu-ui-gtk python3` and use the GRUB tool names
`GRUB_FILE=grub2-file GRUB_MKRESCUE=grub2-mkrescue` when invoking `make`.
`make run QEMU_DISPLAY=sdl` selects an installed SDL backend.

| Command | Result |
| --- | --- |
| `make` | Builds `build/kernel.elf` and `build/syllaslopos.iso` |
| `make run` | Opens the VGA console and mirrors command results through COM1 |
| `make run-desktop` | Boots the windowed desktop |
| `make run-serial` | Boots headlessly with COM1 on stdio |
| `make test` | Checks the ELF and original serial boot marker in QEMU |
| `make test-faults` | Boots once per fatal fault kind and checks the COM1 report and the crash screen |
| `make test-console` | Runs host tests, drives PS/2 and COM1 in the guest, checks the desktop and captures VGA screenshots |
| `make test-desktop` | Drives the desktop with the PS/2 keyboard and mouse and captures screenshots |
| `make test-bench` | Prints what 1,000 `TIME` calls and one `FB_BLIT` frame cost from `/bin/bench`, on one and two CPUs |
| `make debug` | Pauses QEMU for GDB on `127.0.0.1:1234` |

A separate image configured for text-mode recovery can be built and run with
`make BUILD=build/recovery GRUB_DEFAULT=serial run-serial`. For an 800×600
image, use `make BUILD=build/compact GRUB_DEFAULT=compact run`. Add
`OUT=build` to either to reuse the kernel and programs already compiled in
`build/` and stage only the image and its data disk, as the test targets do.

## Use the console

Use Ctrl+P or F1 to find commands and Ctrl+R to search history.
Enter stages the selected command in the prompt. Tab completes names
and arguments. Right accepts a muted suggestion at the end of an input.
Ctrl+A and Ctrl+E jump to the ends of the line, Ctrl+Left and Ctrl+Right
move by word, Ctrl+W erases a word and Ctrl+K erases to the end.
Press Esc to close a view (Ctrl+] over COM1).

Try `calc (0xff & 15) * 4`, `base 4096`, `memmap`, and `sysinfo`.
`fault int3` exercises the exception path and returns; `fault null` shows
the crash report (and halts the machine).
`keys` lists shortcuts. See [the console guide](docs/CONSOLE.md) for the
controls and [CLI research](docs/CLI-RESEARCH.md) for the design choices.

## Use the desktop

The desktop has the early-2000s Syllable look: grey bevelled widgets,
gradient title bars, drawn icons, a wallpaper with the Syllaslop emblem,
and a Dock along the top with the launcher, a button per open window and
a clock. Click the launcher or press Ctrl+Esc to open Terminal, System
Monitor, Calculator, Clock, Appearance or About, or double-click an icon
on the desktop. Title bars have close, minimise and zoom buttons. Alt+Tab
switches windows. The Terminal is the full console. See
[the desktop guide](docs/DESKTOP.md).

The kernel source is MIT-licensed. The ISO incorporates GRUB under its
upstream licensing. The bundled glyph outlines are derived from DejaVu Sans Mono.
See [references and licenses](docs/REFERENCES.md).
