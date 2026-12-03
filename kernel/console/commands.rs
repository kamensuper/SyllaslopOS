use core::arch::{asm, x86_64::__cpuid};

use super::state::{Change, Console, Theme, Tone, View};
use super::unix;
use crate::bootinfo::{BootInfo, Memory, Video};

pub const VERSION: &str = "0.3.0";

pub struct Cpu {
    vendor: [u8; 12],
    brand: [u8; 48],
    family: u32,
    model: u32,
    stepping: u32,
    nx: bool,
}

impl Default for Cpu {
    fn default() -> Self {
        Self {
            vendor: [0; 12],
            brand: [0; 48],
            family: 0,
            model: 0,
            stepping: 0,
            nx: false,
        }
    }
}

impl Cpu {
    fn read() -> Self {
        // SAFETY: long mode requires a CPU with CPUID; maximum leaves are
        // checked before querying optional fields.
        unsafe {
            let base = __cpuid(0);
            let ext = __cpuid(0x8000_0000).eax;
            let mut cpu = Self::default();
            cpu.vendor[..4].copy_from_slice(&base.ebx.to_le_bytes());
            cpu.vendor[4..8].copy_from_slice(&base.edx.to_le_bytes());
            cpu.vendor[8..].copy_from_slice(&base.ecx.to_le_bytes());
            if base.eax >= 1 {
                let version = __cpuid(1).eax;
                let family = (version >> 8) & 15;
                cpu.family = family
                    + if family == 15 {
                        (version >> 20) & 255
                    } else {
                        0
                    };
                cpu.model = (version >> 4) & 15;
                if matches!(family, 6 | 15) {
                    cpu.model |= (version >> 12) & 0xf0;
                }
                cpu.stepping = version & 15;
            }
            if ext >= 0x8000_0001 {
                cpu.nx = __cpuid(0x8000_0001).edx & (1 << 20) != 0;
            }
            if ext >= 0x8000_0004 {
                for (i, leaf) in cpu.brand.chunks_exact_mut(16).enumerate() {
                    let r = __cpuid(0x8000_0002 + i as u32);
                    for (chunk, word) in leaf.chunks_exact_mut(4).zip([r.eax, r.ebx, r.ecx, r.edx])
                    {
                        chunk.copy_from_slice(&word.to_le_bytes());
                    }
                }
            }
            cpu
        }
    }

    fn vendor(&self) -> &str {
        cpu_string(&self.vendor)
    }

    fn brand(&self) -> &str {
        cpu_string(&self.brand)
    }
}

fn cpu_string(bytes: &[u8]) -> &str {
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    core::str::from_utf8(&bytes[..end])
        .unwrap_or("")
        .trim_ascii()
}

#[derive(Default)]
pub struct Services {
    pub cpu: Cpu,
    pub memory: Option<Memory>,
    pub video: Option<Video>,
    pub loader: Option<&'static str>,
    pub boot_blob: Option<(u64, usize)>,
    pub keyboard: bool,
    boot: Option<BootInfo<'static>>,
    pub frame_bytes: u64,
    pub initial_bytes: u64,
    pub last_draw_bytes: u64,
}

impl Services {
    pub fn collect(boot: Option<&BootInfo<'static>>, video: Option<Video>, keyboard: bool) -> Self {
        let (loader, memory, boot_blob) = boot.map_or((None, None, None), |boot| {
            (
                boot.loader(),
                boot.memory(),
                Some((boot.address(), boot.size())),
            )
        });
        Self {
            cpu: Cpu::read(),
            boot: boot.copied(),
            memory,
            video,
            loader,
            boot_blob,
            keyboard,
            ..Self::default()
        }
    }
}

#[derive(Clone, Copy)]
enum Args {
    None,
    Text,
    Choices(&'static [&'static str]),
}

#[derive(Clone, Copy)]
enum Need {
    Base,
    MemoryMap,
    Graphics,
    Keyboard,
}

pub struct Command {
    pub name: &'static str,
    pub usage: &'static str,
    pub description: &'static str,
    args: Args,
    need: Need,
    handler: fn(&mut Console, &Services, &str) -> Change,
}

const fn cmd(
    name: &'static str,
    usage: &'static str,
    description: &'static str,
    args: Args,
    need: Need,
    handler: fn(&mut Console, &Services, &str) -> Change,
) -> Command {
    Command {
        name,
        usage,
        description,
        args,
        need,
        handler,
    }
}

pub static REGISTRY: &[Command] = &[
    cmd(
        "help",
        "help [filter]",
        "Search the command reference",
        Args::Text,
        Need::Base,
        help,
    ),
    cmd(
        "sysinfo",
        "sysinfo",
        "Open the system overview",
        Args::None,
        Need::Base,
        sysinfo,
    ),
    cmd(
        "cpu",
        "cpu",
        "Read processor information",
        Args::None,
        Need::Base,
        cpu,
    ),
    cmd(
        "memory",
        "memory",
        "Summarize the firmware memory map",
        Args::None,
        Need::MemoryMap,
        memory,
    ),
    cmd(
        "bootinfo",
        "bootinfo",
        "Inspect the Multiboot2 handoff",
        Args::None,
        Need::Base,
        bootinfo,
    ),
    cmd(
        "devices",
        "devices",
        "Show active boot interfaces",
        Args::None,
        Need::Base,
        devices,
    ),
    cmd(
        "metrics",
        "metrics",
        "Inspect framebuffer write counters",
        Args::None,
        Need::Graphics,
        metrics,
    ),
    cmd(
        "history",
        "history",
        "Recall a command from this boot",
        Args::None,
        Need::Base,
        history,
    ),
    cmd(
        "echo",
        "echo [text]",
        "Print text to the activity log",
        Args::Text,
        Need::Base,
        echo,
    ),
    cmd(
        "clear",
        "clear",
        "Clear the activity log",
        Args::None,
        Need::Base,
        clear,
    ),
    cmd(
        "theme",
        "theme [name]",
        "Select graphite, ember or mono",
        Args::Choices(&["graphite", "ember", "mono"]),
        Need::Base,
        theme,
    ),
    cmd(
        "zoom",
        "zoom [1|2]",
        "Set the text scale",
        Args::Choices(&["1", "2"]),
        Need::Graphics,
        zoom,
    ),
    cmd(
        "calc",
        "calc <expression>",
        "Compute integer arithmetic and bitwise expressions",
        Args::Text,
        Need::Base,
        calc,
    ),
    cmd(
        "base",
        "base <expression>",
        "Show decimal, hex, octal and binary",
        Args::Text,
        Need::Base,
        base,
    ),
    cmd(
        "memmap",
        "memmap [page]",
        "List physical ranges from the bootloader",
        Args::Text,
        Need::MemoryMap,
        memmap,
    ),
    cmd(
        "keys",
        "keys",
        "Show console keyboard shortcuts",
        Args::None,
        Need::Base,
        keys,
    ),
    cmd(
        "version",
        "version",
        "Show the console version",
        Args::None,
        Need::Base,
        version,
    ),
    cmd(
        "about",
        "about",
        "Describe this build of SyllaslopOS",
        Args::None,
        Need::Base,
        about,
    ),
    cmd(
        "uptime",
        "uptime",
        "Check monotonic clock availability",
        Args::None,
        Need::Base,
        uptime,
    ),
    cmd(
        "fault",
        "fault <kind>",
        "Raise a CPU exception: int3 ud de gp null stack",
        Args::Choices(FAULTS),
        Need::Base,
        fault,
    ),
    cmd(
        "reboot",
        "reboot confirm",
        "Reset this machine through i8042",
        Args::Choices(&["confirm"]),
        Need::Keyboard,
        reboot,
    ),
    cmd(
        "halt",
        "halt confirm",
        "Stop the boot CPU",
        Args::Choices(&["confirm"]),
        Need::Base,
        halt,
    ),
    cmd(
        "date",
        "date",
        "Show the local date, time and time zone",
        Args::None,
        Need::Base,
        date,
    ),
    cmd(
        "tz",
        "tz [utc | +3 | -3:30]",
        "Show or set the time zone (a fixed offset from UTC)",
        Args::Text,
        Need::Base,
        tz,
    ),
    cmd(
        "cal",
        "cal [month [year]]",
        "Show a month calendar (weeks start on Monday)",
        Args::Text,
        Need::Base,
        cal,
    ),
    cmd(
        "timesync",
        "timesync",
        "Set the clock from internet time (pool.ntp.org)",
        Args::None,
        Need::Base,
        sync,
    ),
    cmd(
        "pwd",
        "pwd",
        "Print the working folder",
        Args::Text,
        Need::Base,
        unix::pwd,
    ),
    cmd(
        "cd",
        "cd [folder]",
        "Change the working folder (no folder: the top)",
        Args::Text,
        Need::Base,
        unix::cd,
    ),
    cmd(
        "ls",
        "ls [-l] [path ...]",
        "List a folder; -l shows sizes",
        Args::Text,
        Need::Base,
        unix::ls,
    ),
    cmd(
        "cat",
        "cat [-n] [file ...]",
        "Print files; -n numbers the lines",
        Args::Text,
        Need::Base,
        unix::cat,
    ),
    cmd(
        "head",
        "head [-n lines] [file ...]",
        "Print the first lines of files (10)",
        Args::Text,
        Need::Base,
        unix::head,
    ),
    cmd(
        "tail",
        "tail [-n lines] [file]",
        "Print the last lines of a file (10)",
        Args::Text,
        Need::Base,
        unix::tail,
    ),
    cmd(
        "wc",
        "wc [-l] [-w] [-c] [file ...]",
        "Count lines, words and bytes",
        Args::Text,
        Need::Base,
        unix::wc,
    ),
    cmd(
        "grep",
        "grep [-i] [-v] [-n] [-c] text [file ...]",
        "Print lines containing text",
        Args::Text,
        Need::Base,
        unix::grep,
    ),
    cmd(
        "cp",
        "cp file destination",
        "Copy a file (into a folder, or to a new name)",
        Args::Text,
        Need::Base,
        unix::cp,
    ),
    cmd(
        "mv",
        "mv file destination",
        "Move or rename a file",
        Args::Text,
        Need::Base,
        unix::mv,
    ),
    cmd(
        "rm",
        "rm file ...",
        "Delete files",
        Args::Text,
        Need::Base,
        unix::rm,
    ),
    cmd(
        "rmdir",
        "rmdir folder ...",
        "Delete empty folders",
        Args::Text,
        Need::Base,
        unix::rmdir,
    ),
    cmd(
        "mkdir",
        "mkdir [-p] folder ...",
        "Make folders; -p makes the missing parents too",
        Args::Text,
        Need::Base,
        unix::mkdir,
    ),
    cmd(
        "touch",
        "touch file ...",
        "Create empty files that do not exist yet",
        Args::Text,
        Need::Base,
        unix::touch,
    ),
    cmd(
        "cmp",
        "cmp file1 file2",
        "Compare two files byte by byte",
        Args::Text,
        Need::Base,
        unix::cmp,
    ),
    cmd(
        "stat",
        "stat path",
        "Show a file's type, size and first cluster",
        Args::Text,
        Need::Base,
        unix::stat,
    ),
    cmd(
        "df",
        "df",
        "Show disk size and free space",
        Args::Text,
        Need::Base,
        unix::df,
    ),
    cmd(
        "find",
        "find [folder] [-name pattern]",
        "List files below a folder; * and ? wildcards",
        Args::Text,
        Need::Base,
        unix::find,
    ),
    cmd(
        "hexdump",
        "hexdump [-n bytes] file",
        "Show a file's bytes in hex (first 256)",
        Args::Text,
        Need::Base,
        unix::hexdump,
    ),
    cmd(
        "uname",
        "uname [-a | -s | -n | -r | -m]",
        "Print the system name and version",
        Args::Text,
        Need::Base,
        unix::uname,
    ),
    cmd(
        "whoami",
        "whoami",
        "Print the user name",
        Args::Text,
        Need::Base,
        unix::whoami,
    ),
    cmd(
        "hostname",
        "hostname",
        "Print the machine name",
        Args::Text,
        Need::Base,
        unix::hostname,
    ),
    cmd(
        "sort",
        "sort [-r] [-n] [-u] [file]",
        "Sort lines; -r reverse, -n by number, -u drop repeats",
        Args::Text,
        Need::Base,
        unix::sort,
    ),
    cmd(
        "uniq",
        "uniq [-c] [file]",
        "Drop repeated neighbouring lines; -c counts them",
        Args::Text,
        Need::Base,
        unix::uniq,
    ),
    cmd(
        "tr",
        "tr [-d] set1 [set2]",
        "Swap or delete characters in piped text (a-z ranges)",
        Args::Text,
        Need::Base,
        unix::tr,
    ),
    cmd(
        "cut",
        "cut -d char -f list [file]",
        "Pick fields (or -c characters) from each line",
        Args::Text,
        Need::Base,
        unix::cut,
    ),
    cmd(
        "sed",
        "sed [-n] script [file]",
        "Edit lines: s/old/new/[g], Np, Nd, /text/p, /text/d",
        Args::Text,
        Need::Base,
        unix::sed,
    ),
    cmd(
        "rev",
        "rev [file]",
        "Reverse each line",
        Args::Text,
        Need::Base,
        unix::rev,
    ),
    cmd(
        "tee",
        "tee [-a] file",
        "Save piped text to a file and pass it on",
        Args::Text,
        Need::Base,
        unix::tee,
    ),
    cmd(
        "seq",
        "seq [first [step]] last",
        "Count from first to last",
        Args::Text,
        Need::Base,
        unix::seq,
    ),
    cmd(
        "yes",
        "yes [text]",
        "Repeat a line (1000 times here)",
        Args::Text,
        Need::Base,
        unix::yes,
    ),
    cmd(
        "basename",
        "basename path [suffix]",
        "Print the last part of a path",
        Args::Text,
        Need::Base,
        unix::basename,
    ),
    cmd(
        "dirname",
        "dirname path",
        "Print the folder part of a path",
        Args::Text,
        Need::Base,
        unix::dirname,
    ),
    cmd(
        "true",
        "true",
        "Do nothing, successfully (for && and ||)",
        Args::Text,
        Need::Base,
        unix::r#true,
    ),
    cmd(
        "false",
        "false",
        "Do nothing, and fail (for && and ||)",
        Args::Text,
        Need::Base,
        unix::r#false,
    ),
    cmd(
        "sleep",
        "sleep seconds",
        "Wait up to 10 seconds",
        Args::Text,
        Need::Base,
        unix::sleep,
    ),
    cmd(
        "run",
        "run program [arguments ...]",
        "Run a program from the disk in ring 3 (or just type its name)",
        Args::Text,
        Need::Base,
        unix::run,
    ),
    cmd(
        "ps",
        "ps",
        "List running programs",
        Args::Text,
        Need::Base,
        unix::ps,
    ),
    cmd(
        "kill",
        "kill pid",
        "Stop a running program",
        Args::Text,
        Need::Base,
        unix::kill,
    ),
];

/// Whether `name` is a built-in command (these come before /bin).
pub(super) fn is_builtin(name: &str) -> bool {
    REGISTRY.iter().any(|c| c.name.eq_ignore_ascii_case(name))
}

/// Run a command line: one command, or a shell line with pipes,
/// redirection and `;` / `&&` / `||` (see `unix::shell`).
pub fn run(console: &mut Console, services: &Services, text: &str) -> Change {
    if unix::is_shell(text) {
        return unix::shell(console, services, text);
    }
    console.failed = false;
    run_single(console, services, text)
}

pub(super) fn run_single(console: &mut Console, services: &Services, text: &str) -> Change {
    let end = text.find(' ').unwrap_or(text.len());
    let (name, rest) = text.split_at(end);
    let argument = rest.trim_ascii();
    let Some(command) = REGISTRY.iter().find(|c| c.name.eq_ignore_ascii_case(name)) else {
        if unix::is_program(&console.cwd, name) {
            return unix::run(console, services, text);
        }
        console.log(Tone::Error, format_args!("slc: {name}: command not found"));
        return Change::Report;
    };
    let valid = match command.args {
        Args::None => argument.is_empty(),
        Args::Text => true,
        Args::Choices(choices) => argument.is_empty() || choices.contains(&argument),
    };
    if !valid {
        console.log(Tone::Error, format_args!("Usage: {}", command.usage));
        return Change::Report;
    }
    let missing = match command.need {
        Need::MemoryMap if services.memory.is_none() => {
            Some("The bootloader memory map is unavailable.")
        }
        Need::Graphics if services.video.is_none() => {
            Some("This command needs an active framebuffer.")
        }
        Need::Keyboard if !services.keyboard => Some("The i8042 controller is unavailable."),
        _ => None,
    };
    if let Some(reason) = missing {
        console.log(Tone::Error, format_args!("{reason}"));
        return Change::Report;
    }
    console.current = command.name;
    (command.handler)(console, services, argument)
}

/// Completion matches without regard to case, as command lookup does.
pub fn complete(first: &str, rest: Option<&str>, mut emit: impl FnMut(&'static str)) {
    let begins = |name: &str, typed: &str| {
        name.as_bytes()
            .get(..typed.len())
            .is_some_and(|head| head.eq_ignore_ascii_case(typed.as_bytes()))
    };
    if let Some(rest) = rest {
        let Some(command) = REGISTRY.iter().find(|c| c.name.eq_ignore_ascii_case(first)) else {
            return;
        };
        if command.name == "help" {
            for next in REGISTRY.iter().filter(|c| begins(c.name, rest)) {
                emit(next.name);
            }
        } else if let Args::Choices(choices) = command.args {
            for &choice in choices.iter().filter(|choice| begins(choice, rest)) {
                emit(choice);
            }
        }
    } else {
        for command in REGISTRY.iter().filter(|c| begins(c.name, first)) {
            emit(command.name);
        }
    }
}

fn help(console: &mut Console, _: &Services, args: &str) -> Change {
    console.help(args)
}
fn history(console: &mut Console, _: &Services, _: &str) -> Change {
    console.history()
}
fn clear(console: &mut Console, _: &Services, _: &str) -> Change {
    console.clear()
}

fn echo(console: &mut Console, _: &Services, args: &str) -> Change {
    console.log(Tone::Text, format_args!("{args}"));
    Change::Report
}

fn version(console: &mut Console, _: &Services, _: &str) -> Change {
    console.log(
        Tone::Text,
        format_args!("Syllaslop Console {VERSION} / x86_64"),
    );
    Change::Report
}

fn about(console: &mut Console, _: &Services, _: &str) -> Change {
    console.log(
        Tone::Text,
        format_args!("SyllaslopOS is an independent x86-64 successor to Slopix."),
    );
    console.log(
        Tone::Muted,
        format_args!("This recovery console runs inside the freestanding Rust kernel."),
    );
    Change::Report
}

fn sysinfo(console: &mut Console, services: &Services, _: &str) -> Change {
    console.open(View::System);
    console.detail(Tone::Accent, format_args!("SYSTEM OVERVIEW"));
    console.detail(
        Tone::Text,
        format_args!("Kernel      SyllaslopOS / x86_64 (Rust no_std)"),
    );
    console.detail(
        Tone::Text,
        format_args!(
            "Environment slc {VERSION} / {}",
            if crate::user::is_async() { "Desktop + ring-3" } else { "console + ring-3" }
        ),
    );
    console.detail(
        Tone::Text,
        format_args!("Boot        {}", services.loader.unwrap_or("Multiboot2")),
    );
    let online = crate::smp::online();
    let listed = crate::smp::listed();
    console.detail(
        Tone::Text,
        format_args!("Processor   {} ({online}/{listed} CPUs)", services.cpu.vendor()),
    );
    if let Some(memory) = services.memory {
        let free_kib = crate::arena::ram().remaining() / 1024;
        if free_kib > 0 {
            console.detail(
                Tone::Text,
                format_args!(
                    "Memory      {} MiB RAM / {} KiB arena free",
                    memory.usable_bytes / 1_048_576,
                    free_kib
                ),
            );
        } else {
            console.detail(
                Tone::Text,
                format_args!(
                    "Memory      {} MiB reported by firmware",
                    memory.usable_bytes / 1_048_576
                ),
            );
        }
    }
    if let Some(video) = services.video {
        console.detail(
            Tone::Text,
            format_args!(
                "Display     {}x{} {}bpp{}",
                video.width,
                video.height,
                video.bpp,
                if crate::user::is_async() { " (double-buffered)" } else { "" }
            ),
        );
    } else {
        console.detail(Tone::Text, format_args!("Display     COM1 recovery"));
    }
    console.detail(
        Tone::Muted,
        format_args!(
            "Execution   {} / ring-3 SYSCALL / preemptive",
            if online > 1 { "SMP" } else { "single-core" }
        ),
    );
    Change::Report
}

fn cpu(console: &mut Console, services: &Services, _: &str) -> Change {
    let cpu = &services.cpu;
    console.open(View::Cpu);
    console.detail(Tone::Accent, format_args!("PROCESSOR / CPUID"));
    console.detail(Tone::Text, format_args!("Vendor      {}", cpu.vendor()));
    if !cpu.brand().is_empty() {
        console.detail(Tone::Text, format_args!("Brand       {}", cpu.brand()));
    }
    console.detail(
        Tone::Text,
        format_args!(
            "Signature   family {} / model {} / stepping {}",
            cpu.family, cpu.model, cpu.stepping
        ),
    );
    console.detail(Tone::Text, format_args!("Mode        x86-64 long mode"));
    console.detail(
        Tone::Text,
        format_args!("CPUs        {} running of {} listed (programs run on CPUs 1+, CPU 0 serves their calls)", crate::smp::online(), crate::smp::listed()),
    );

    console.detail(
        Tone::Text,
        format_args!(
            "Execute disable   {}",
            if cpu.nx { "available" } else { "unavailable" }
        ),
    );
    Change::Report
}

fn memory(console: &mut Console, services: &Services, _: &str) -> Change {
    let Some(memory) = services.memory else {
        return Change::Report;
    };
    console.open(View::Memory);
    console.detail(Tone::Accent, format_args!("FIRMWARE MEMORY MAP"));
    console.detail(
        Tone::Text,
        format_args!("Map entries      {}", memory.regions),
    );
    console.detail(
        Tone::Text,
        format_args!("Usable regions   {}", memory.usable_regions),
    );
    console.detail(
        Tone::Text,
        format_args!(
            "Usable bytes     {} ({} MiB)",
            memory.usable_bytes,
            memory.usable_bytes / 1_048_576
        ),
    );
    console.detail(Tone::Muted, format_args!("Allocator        unavailable"));
    Change::Report
}

fn bootinfo(console: &mut Console, services: &Services, _: &str) -> Change {
    console.open(View::Boot);
    console.detail(Tone::Accent, format_args!("MULTIBOOT2 HANDOFF"));
    console.detail(
        Tone::Text,
        format_args!("Loader        {}", services.loader.unwrap_or("Unavailable")),
    );
    if let Some((address, size)) = services.boot_blob {
        console.detail(
            Tone::Text,
            format_args!("Info address  0x{address:08x} physical / {size} bytes"),
        );
    } else {
        console.detail(
            Tone::Muted,
            format_args!("Boot information tags unavailable."),
        );
    }
    if let Some(video) = services.video {
        console.detail(
            Tone::Text,
            format_args!(
                "Framebuffer   0x{:08x} physical / pitch {} bytes",
                video.phys, video.pitch
            ),
        );
    }
    Change::Report
}

fn devices(console: &mut Console, services: &Services, _: &str) -> Change {
    console.open(View::Devices);
    console.detail(Tone::Accent, format_args!("ACTIVE BOOT INTERFACES"));
    console.detail(Tone::Text, format_args!("COM1       0x3f8 / 115200 8N1"));
    if services.keyboard {
        console.detail(
            Tone::Text,
            format_args!("i8042      first port / translated US set 1"),
        );
    }
    if services.video.is_some() {
        console.detail(
            Tone::Text,
            format_args!("Framebuffer  Multiboot2 direct RGB"),
        );
    }
    console.detail(
        Tone::Muted,
        format_args!("Device enumeration is unavailable."),
    );
    Change::Report
}

fn metrics(console: &mut Console, services: &Services, _: &str) -> Change {
    console.log(
        Tone::Text,
        format_args!(
            "Framebuffer writes: {} bytes since boot",
            services.frame_bytes
        ),
    );
    console.log(
        Tone::Text,
        format_args!(
            "First frame: {} bytes / last update: {} bytes",
            services.initial_bytes, services.last_draw_bytes
        ),
    );
    Change::Report
}

fn theme(console: &mut Console, _: &Services, args: &str) -> Change {
    console.theme = match args {
        "graphite" => Theme::Graphite,
        "ember" => Theme::Ember,
        "mono" => Theme::Mono,
        _ => {
            console.log(
                Tone::Muted,
                format_args!(
                    "Theme: {}. Choices: graphite, ember, mono.",
                    console.theme.label()
                ),
            );
            return Change::Report;
        }
    };
    console.log(
        Tone::Success,
        format_args!("Theme set to {}.", console.theme.label()),
    );
    Change::Full
}

fn zoom(console: &mut Console, _: &Services, args: &str) -> Change {
    let scale = match args {
        "1" => 1,
        "2" => 2,
        _ => {
            let current = console.zoom;
            console.log(
                Tone::Muted,
                format_args!("Text scale: {current}. Choices: 1, 2."),
            );
            return Change::Report;
        }
    };
    console.zoom = scale;
    console.log(Tone::Success, format_args!("Text scale set to {scale}."));
    Change::Full
}

fn calc(console: &mut Console, _: &Services, args: &str) -> Change {
    print_number(console, args, false)
}

fn base(console: &mut Console, _: &Services, args: &str) -> Change {
    print_number(console, args, true)
}

fn print_number(console: &mut Console, args: &str, all_bases: bool) -> Change {
    match super::numbers::evaluate(args) {
        Ok(value) if all_bases => {
            let sign = if value < 0 { "-" } else { "" };
            let magnitude = value.unsigned_abs();
            console.log(Tone::Text, format_args!("dec  {value}"));
            console.log(Tone::Text, format_args!("hex  {sign}0x{magnitude:x}"));
            console.log(Tone::Text, format_args!("oct  {sign}0o{magnitude:o}"));
            console.log(Tone::Text, format_args!("bin  {sign}0b{magnitude:b}"));
        }
        Ok(value) => console.log(Tone::Success, format_args!("= {value}")),
        Err(reason) => console.log(Tone::Error, format_args!("{reason}")),
    }
    Change::Report
}

fn memmap(console: &mut Console, services: &Services, arg: &str) -> Change {
    const PAGE: usize = 24;
    let Some(regions) = services.boot.as_ref().and_then(BootInfo::regions) else {
        console.log(
            Tone::Error,
            format_args!("The bootloader memory map is unavailable."),
        );
        return Change::Report;
    };
    let count = services.memory.map_or(0, |memory| memory.regions);
    let pages = count.div_ceil(PAGE).max(1);
    let page = if arg.is_empty() {
        Some(1)
    } else {
        arg.parse::<usize>().ok()
    };
    let Some(page) = page.filter(|page| (1..=pages).contains(page)) else {
        console.log(
            Tone::Error,
            format_args!("Use memmap <page> with a page from 1 through {pages}."),
        );
        return Change::Report;
    };
    console.open(View::Map);
    console.detail(
        Tone::Accent,
        format_args!("PHYSICAL MEMORY MAP  /  {page} of {pages}"),
    );
    console.detail(
        Tone::Muted,
        format_args!("START                END (EXCLUSIVE)      TYPE"),
    );
    for range in regions.skip((page - 1) * PAGE).take(PAGE).flatten() {
        let kind = match range.kind {
            1 => "usable",
            2 => "reserved",
            3 => "ACPI reclaimable",
            4 => "ACPI NVS",
            5 => "bad RAM",
            _ => "other",
        };
        console.detail(
            Tone::Text,
            format_args!("{:016x}     {:016x}     {kind}", range.start, range.end),
        );
    }
    Change::Report
}

fn keys(console: &mut Console, _: &Services, _: &str) -> Change {
    console.open(View::System);
    console.detail(Tone::Accent, format_args!("KEYBOARD"));
    for line in [
        "Ctrl+P / F1    find a command",
        "Ctrl+R         search this boot's history",
        "Right          accept inline suggestion at end",
        "Tab            complete command or argument",
        "Up / Down      recall history or select a match",
        "Ctrl+A / E     move to the start or end of the line",
        "Ctrl+Left/Right  move by word (COM1: Alt+B / Alt+F)",
        "Ctrl+W / K     erase the previous word or to the end",
        "Ctrl+U         erase the line",
        "PgUp / PgDn    scroll output or page through matches",
        "Ctrl+L         clear output",
        "Esc            return to prompt (COM1: Ctrl+])",
    ] {
        console.detail(Tone::Text, format_args!("{line}"));
    }
    Change::Report
}

/// "+3", "-3:30", "5:45", "utc", "0" -> minutes east of UTC, on a
/// 15-minute step inside UTC-12..UTC+14.
pub fn parse_offset(text: &str) -> Option<i32> {
    let text = text.trim();
    if text.eq_ignore_ascii_case("utc") || text.eq_ignore_ascii_case("gmt") {
        return Some(0);
    }
    let text = text.strip_prefix("UTC").or_else(|| text.strip_prefix("utc")).unwrap_or(text);
    let (sign, rest) = match text.as_bytes().first()? {
        b'-' => (-1, &text[1..]),
        b'+' => (1, &text[1..]),
        _ => (1, text),
    };
    let (hours, minutes) = match rest.split_once(':') {
        Some((h, m)) => (h.parse::<i32>().ok()?, m.parse::<i32>().ok()?),
        None => (rest.parse::<i32>().ok()?, 0),
    };
    if !(0..=14).contains(&hours) || ![0, 15, 30, 45].contains(&minutes) {
        return None;
    }
    let offset = sign * (hours * 60 + minutes);
    (crate::time::MIN_OFFSET..=crate::time::MAX_OFFSET).contains(&offset).then_some(offset)
}

/// The lines of a month calendar: a title, the weekday header, then the
/// weeks (Monday first). `today` (a day of this month) is marked with '*'.
pub fn cal_lines(year: i32, month: u8, today: Option<u8>, mut emit: impl FnMut(&str)) {
    let mut buf = [0u8; 32];
    let mut title = crate::time::Out::new(&mut buf);
    let _ = core::fmt::Write::write_fmt(&mut title, format_args!("{} {}", crate::time::MONTHS_LONG[(month as usize + 11) % 12], year));
    let title = core::str::from_utf8(title.text()).unwrap_or("");
    let mut head = [b' '; 32];
    let pad = (20usize.saturating_sub(title.len())) / 2;
    head[pad..pad + title.len()].copy_from_slice(title.as_bytes());
    emit(core::str::from_utf8(&head[..pad + title.len()]).unwrap_or(""));
    emit("Mo Tu We Th Fr Sa Su");
    let first = crate::time::weekday(crate::time::days_from_civil(year, month, 1)) as usize;
    let mut line = [b' '; 21];
    let mut col = first;
    for day in 1..=crate::time::month_len(year, month) {
        let at = col * 3;
        if day >= 10 {
            line[at] = b'0' + day / 10;
        }
        line[at + 1] = b'0' + day % 10;
        line[at + 2] = if today == Some(day) { b'*' } else { b' ' };
        col += 1;
        if col == 7 || day == crate::time::month_len(year, month) {
            let end = line.iter().rposition(|&b| b != b' ').map_or(0, |i| i + 1);
            emit(core::str::from_utf8(&line[..end]).unwrap_or(""));
            line = [b' '; 21];
            col = 0;
        }
    }
}

fn text_of<'a>(out: &'a crate::time::Out<'_>) -> &'a str {
    core::str::from_utf8(out.text()).unwrap_or("?")
}

fn date(console: &mut Console, _: &Services, _: &str) -> Change {
    let p = crate::desktop::prefs::get();
    let Some(t) = crate::time::local(p.offset()) else {
        console.log(Tone::Error, format_args!("The clock cannot be read yet."));
        return Change::Report;
    };
    let mut buf = [0u8; 96];
    let mut out = crate::time::Out::new(&mut buf);
    let _ = crate::time::write_long_date(&mut out, &t);
    let _ = core::fmt::Write::write_str(&mut out, ", ");
    let _ = crate::time::write_time(&mut out, &t, p.hour12, true);
    let _ = core::fmt::Write::write_str(&mut out, "  ");
    let _ = crate::time::write_zone(&mut out, t.offset);
    console.log(Tone::Text, format_args!("{}", text_of(&out)));
    match (crate::time::since_sync(), crate::time::sync_error()) {
        (Some(ms), _) => console.log(Tone::Muted, format_args!("Synced {} min ago from pool.ntp.org.", ms / 60_000)),
        (None, Some(problem)) => console.log(Tone::Muted, format_args!("Not synced: {problem}")),
        (None, None) => console.log(Tone::Muted, format_args!("Not synced: using the PC clock. Try timesync.")),
    }
    Change::Report
}

fn tz(console: &mut Console, _: &Services, args: &str) -> Change {
    let mut p = crate::desktop::prefs::get();
    if !args.is_empty() {
        let Some(offset) = parse_offset(args) else {
            console.log(Tone::Error, format_args!("Not a time zone: {args}"));
            console.log(Tone::Muted, format_args!("Use utc, +3, -3:30 or +5:45 (UTC-12 to UTC+14, 15-minute steps)."));
            return Change::Report;
        };
        p.set_offset(offset);
        crate::desktop::prefs::save(p);
    }
    let mut buf = [0u8; 16];
    let mut out = crate::time::Out::new(&mut buf);
    let _ = crate::time::write_zone(&mut out, p.offset());
    let verb = if args.is_empty() { "Time zone" } else { "Time zone set to" };
    console.log(Tone::Text, format_args!("{verb} {} (a fixed offset; no summer time).", text_of(&out)));
    Change::Report
}

fn cal(console: &mut Console, _: &Services, args: &str) -> Change {
    let now = crate::time::local(crate::desktop::prefs::get().offset());
    let mut words = args.split_ascii_whitespace();
    let month = match words.next() {
        Some(m) => m.parse::<u8>().ok().filter(|m| (1..=12).contains(m)),
        None => now.map(|t| t.month),
    };
    let year = match words.next() {
        Some(y) => y.parse::<i32>().ok().filter(|y| (1..=9999).contains(y)),
        None => now.map(|t| t.year).or(Some(2026)),
    };
    let (Some(month), Some(year), None) = (month, year, words.next()) else {
        console.log(Tone::Error, format_args!("Usage: cal [month [year]]"));
        return Change::Report;
    };
    let today = now.filter(|t| (t.year, t.month) == (year, month)).map(|t| t.day);
    cal_lines(year, month, today, |line| console.log(Tone::Text, format_args!("{line}")));
    Change::Report
}

fn sync(console: &mut Console, _: &Services, _: &str) -> Change {
    if crate::user::is_async() {
        // The desktop: sync in the background; the result comes later.
        crate::time::start_sync();
        if crate::time::syncing() {
            crate::time::wait_for_sync(console.owner);
            console.log(Tone::Muted, format_args!("Syncing with pool.ntp.org in the background..."));
        }
        return Change::Report;
    }
    sync_result(console, crate::time::sync());
    Change::Report
}

/// Print how a sync went.
pub fn sync_result(console: &mut Console, result: Result<i64, &'static str>) {
    match result {
        Ok(unix) => {
            let t = crate::time::at(unix, crate::desktop::prefs::get().offset());
            let mut buf = [0u8; 64];
            let mut out = crate::time::Out::new(&mut buf);
            let _ = crate::time::write_long_date(&mut out, &t);
            let _ = core::fmt::Write::write_str(&mut out, ", ");
            let _ = crate::time::write_time(&mut out, &t, false, true);
            console.log(Tone::Text, format_args!("Clock set from pool.ntp.org: {}", text_of(&out)));
        }
        Err(problem) => console.log(Tone::Error, format_args!("Could not sync: {problem}")),
    }
}

fn uptime(console: &mut Console, _: &Services, _: &str) -> Change {
    console.log(
        Tone::Muted,
        format_args!("Uptime needs a calibrated monotonic clock."),
    );
    Change::Report
}

const FAULTS: &[&str] = &["int3", "ud", "de", "gp", "null", "stack"];

/// Deliberately raise a CPU exception. `int3` returns; the others end in a
/// crash report and halt the machine.
fn fault(console: &mut Console, _: &Services, args: &str) -> Change {
    match args {
        "int3" => {
            // SAFETY: the kernel IDT returns from #BP, a trap, to the next
            // instruction with every register restored.
            unsafe { asm!("int3", options(nomem)) };
            console.log(
                Tone::Success,
                format_args!("Breakpoint handled; execution resumed."),
            );
            return Change::Report;
        }
        // SAFETY (all arms below): each raises a fault that the kernel IDT
        // reports and never returns from. None of them touches Rust memory.
        "ud" => unsafe { asm!("ud2", options(noreturn, nomem, nostack)) },
        "de" => unsafe {
            asm!(
                "xor eax, eax",
                "xor edx, edx",
                "div ecx",
                in("ecx") 0u32,
                out("eax") _,
                out("edx") _,
                options(nomem, nostack)
            )
        },
        "gp" => unsafe {
            // A non-canonical address raises #GP rather than #PF.
            asm!(
                "mov {tmp}, [{addr}]",
                addr = in(reg) 0x0000_8000_0000_0000u64,
                tmp = lateout(reg) _,
                options(readonly, nostack)
            )
        },
        "null" => unsafe {
            asm!(
                "mov {tmp}, [{addr}]",
                addr = in(reg) 0u64,
                tmp = lateout(reg) _,
                options(readonly, nostack)
            )
        },
        // Pushing forever runs into the unmapped stack guard page.
        "stack" => unsafe { asm!("55:", "push rax", "jmp 55b", options(noreturn)) },
        _ => {
            console.log(
                Tone::Muted,
                format_args!("Choices: int3 resumes; ud, de, gp, null and stack halt the machine."),
            );
            return Change::Report;
        }
    }
    console.log(
        Tone::Error,
        format_args!("The CPU did not raise the expected exception."),
    );
    Change::Report
}

fn reboot(console: &mut Console, _: &Services, args: &str) -> Change {
    power(console, args, "reboot", Change::Reboot)
}

fn halt(console: &mut Console, _: &Services, args: &str) -> Change {
    power(console, args, "halt", Change::Halt)
}

fn power(console: &mut Console, args: &str, name: &str, change: Change) -> Change {
    if args != "confirm" {
        console.log(Tone::Muted, format_args!("Type {name} confirm to proceed."));
        return Change::Report;
    }
    console.log(Tone::Success, format_args!("Confirmed: {name}."));
    change
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinct_registry_entries_and_real_capability_checks() {
        for (i, command) in REGISTRY.iter().enumerate() {
            assert!(!REGISTRY[..i].iter().any(|c| c.name == command.name));
            assert!(command.usage.starts_with(command.name));
        }
        let mut console = Console::new();
        let system = Services::default();
        assert_eq!(run(&mut console, &system, "frobnicate"), Change::Report);
        assert_eq!(console.row(0).unwrap().text(), "slc: frobnicate: command not found");
        run(&mut console, &system, "cpu extra");
        assert_eq!(console.row(1).unwrap().text(), "Usage: cpu");
        run(&mut console, &system, "memory");
        assert!(console.row(2).unwrap().text().contains("unavailable"));
        run(&mut console, &system, "echo two  spaces");
        assert_eq!(console.row(3).unwrap().text(), "two  spaces");
    }

    #[test]
    fn time_zone_offsets_parse() {
        assert_eq!(parse_offset("utc"), Some(0));
        assert_eq!(parse_offset("+3"), Some(180));
        assert_eq!(parse_offset("3"), Some(180));
        assert_eq!(parse_offset("-3:30"), Some(-210));
        assert_eq!(parse_offset("UTC+5:45"), Some(345));
        assert_eq!(parse_offset("+14"), Some(840));
        assert_eq!(parse_offset("-12"), Some(-720));
        assert_eq!(parse_offset("-13"), None);
        assert_eq!(parse_offset("+3:20"), None, "only quarter hours");
        assert_eq!(parse_offset("moscow"), None);
        assert_eq!(parse_offset(""), None);
    }

    #[test]
    fn cal_draws_a_month_from_monday() {
        let mut lines = std::vec::Vec::new();
        cal_lines(2026, 12, Some(1), |l| lines.push(std::string::String::from(l)));
        assert_eq!(lines[0].trim(), "December 2026");
        assert_eq!(lines[1], "Mo Tu We Th Fr Sa Su");
        assert_eq!(lines[2], "    1* 2  3  4  5  6");
        assert_eq!(lines[6], "28 29 30 31");
        assert_eq!(lines.len(), 7);
        let mut march = std::vec::Vec::new();
        cal_lines(2026, 3, None, |l| march.push(std::string::String::from(l)));
        assert_eq!(march[2], "                   1", "1 March 2026 is a Sunday");
        assert_eq!(march.len(), 2 + 6, "six weeks");
    }

}
