.DEFAULT_GOAL := all
.DELETE_ON_ERROR:

BUILD := build
# Where the compiled outputs go: kernel, runtime, programs, mkdisk and the
# host tests. $(BUILD) holds what differs per GRUB entry: the ISO and its
# data disk. The test targets stage each entry under $(BUILD)/<name> and
# pass OUT down, so everything is compiled once.
OUT ?= $(BUILD)
RUSTC ?= rustc
GRUB_FILE ?= grub-file
GRUB_MKRESCUE ?= grub-mkrescue
GRUB_PLATFORM ?= /usr/lib/grub/i386-pc
GRUB_DEFAULT ?= console
QEMU_DISPLAY ?= gtk
KERNEL_INPUTS := $(shell find kernel -type f \( -name '*.rs' -o -name '*.outline' -o -name '*.bin' \))
# The syscall numbers, compiled into both the kernel and the programs.
ABI_INPUTS := $(wildcard abi/*.rs)
QEMU ?= qemu-system-x86_64
QEMU_BIOS ?=
QEMU_MEMORY ?= 128M
# Sound for `make run`/`run-desktop` (pa, pipewire, alsa, sdl or none).
# Tests and headless runs stay silent.
QEMU_AUDIO ?= pa
# tcg works everywhere; kvm is far faster when /dev/kvm is usable.
QEMU_ACCEL ?= tcg
PYTHON ?= python3
# Freedoom Phase 1, fetched once and shared by every image and the host tests.
WAD ?= build/cache/freedoom1.wad
FAULTS := null ud de gp stack
# Passes output through; under GitHub Actions a failure also becomes
# check-run annotations carrying the errors.
ANNOTATE = $(PYTHON) tools/ci-annotate.py

ISO := $(BUILD)/syllaslopos.iso
KERNEL := $(OUT)/kernel.elf
DISK := $(BUILD)/disk.img
IMAGE_DATE := 2025010100000000
QEMU_FLAGS := -machine pc-i440fx-7.2 -accel $(QEMU_ACCEL) -cpu qemu64 -m $(QEMU_MEMORY) \
	$(if $(QEMU_BIOS),-bios "$(QEMU_BIOS)") -boot d -cdrom "$(ISO)" -nic user,model=e1000 \
	-drive file="$(DISK)",format=raw,if=ide,index=0 -device AC97,audiodev=snd \
	-no-reboot
QEMU_HEADLESS := -display none -monitor none -serial stdio -audiodev none,id=snd

.PHONY: all icons wallpapers font roots wad check test test-host test-console test-faults test-desktop test-bench run run-serial run-desktop debug clean
all: $(ISO)

$(sort $(BUILD) $(OUT)):
	mkdir -p $@

# Rebake the desktop icons after changing assets/icons (output is committed).
icons:
	$(PYTHON) tools/bake-icons.py

# Rebake the photographic wallpapers after changing assets/wallpapers (needs Pillow; output is committed).
wallpapers:
	$(PYTHON) tools/bake-wallpapers.py

# Rebake the interface font from assets/fonts (needs Pillow; output is committed).
font:
	$(PYTHON) tools/bake-font.py

# Rebake the trusted roots from assets/roots/cacert.pem (needs Python cryptography; output is committed).
roots:
	$(PYTHON) tools/bake-roots.py

# Never fails the build: offline, the desktop explains that DOOM has no data.
wad:
	$(PYTHON) tools/fetch-wad.py "$(WAD)"

$(OUT)/boot.o: arch/x86_64/boot.S Makefile | $(OUT)
	$(AS) --64 -o $@ $<

$(OUT)/libkernel.a: kernel/main.rs $(KERNEL_INPUTS) $(ABI_INPUTS) rust-toolchain.toml Makefile | $(OUT)
	$(ANNOTATE) --title kernel-build -- $(RUSTC) --edition=2021 --crate-name syllaslopos --crate-type staticlib \
		--target x86_64-unknown-none -C code-model=kernel -C relocation-model=static \
		-C opt-level=2 -C panic=abort -C codegen-units=1 -o $@ $<

$(KERNEL): $(OUT)/boot.o $(OUT)/libkernel.a arch/x86_64/linker.ld Makefile
	$(LD) -m elf_x86_64 -T arch/x86_64/linker.ld --gc-sections --no-undefined \
		--build-id=none --strip-debug --fatal-warnings -z max-page-size=0x1000 -o $@ $(filter %.o %.a,$^)
	$(GRUB_FILE) --is-x86-multiboot2 $@

# The FAT32 data disk. Rebuilt only when missing, so files saved inside
# SyllaslopOS survive rebuilds of the kernel; `make disk` starts over.
$(OUT)/mkdisk: tools/mkdisk.rs kernel/storage/fat.rs kernel/storage/sample.rs
	mkdir -p "$(OUT)"
	rustc --edition=2021 -O -o "$@" tools/mkdisk.rs

$(DISK): | $(OUT)/mkdisk $(BUILD)
	"$(OUT)/mkdisk" "$(DISK)"

# Programs for ring 3 (user/bin/*.rs), each linked with the runtime library
# (user/syl.rs) into the user window by user/link.ld.
USER_PROGRAMS := $(patsubst user/bin/%.rs,$(OUT)/bin/%,$(wildcard user/bin/*.rs))

# Built for x86_64-unknown-linux-gnu, not -none: its precompiled core uses
# SSE, which ring 3 has (the kernel saves each program's registers).
# no_std; syl.rs supplies mem* and the linker is the toolchain's rust-lld.
USER_TARGET := x86_64-unknown-linux-gnu
USER_LLD := $(shell $(RUSTC) --print sysroot)/lib/rustlib/$(shell $(RUSTC) -vV | sed -n 's/^host: //p')/bin/rust-lld

# The runtime, compiled once; every program links it with --extern.
$(OUT)/libsyl.rlib: user/syl.rs $(ABI_INPUTS) user/font.bin rust-toolchain.toml | $(OUT)
	$(RUSTC) --edition=2021 --crate-name syl --crate-type rlib --target $(USER_TARGET) -C opt-level=2 \
		-C panic=abort -C relocation-model=static -C codegen-units=1 -o $@ $<

$(OUT)/bin/%: user/bin/%.rs $(OUT)/libsyl.rlib user/link.ld rust-toolchain.toml $(wildcard kernel/codec/*.rs)
	mkdir -p "$(OUT)/bin"
	$(RUSTC) --edition=2021 --crate-name $* --target $(USER_TARGET) -C opt-level=2 \
		-C panic=abort -C relocation-model=static -C strip=symbols \
		-C linker=$(USER_LLD) -C linker-flavor=ld.lld -C link-arg=-static \
		-C link-arg=-Tuser/link.ld -C link-arg=--gc-sections \
		--extern syl="$(OUT)/libsyl.rlib" -o $@ $<

.PHONY: programs
programs: $(USER_PROGRAMS)

# Put the programs in /bin on the disk (also on a disk kept from before).
# The stamp is per disk: each $(BUILD) installs the one set of programs.
$(BUILD)/bin.stamp: $(USER_PROGRAMS) $(OUT)/mkdisk | $(DISK)
	"$(OUT)/mkdisk" --install "$(DISK)" "$(OUT)/bin"
	touch "$@"

.PHONY: disk
disk:
	rm -f "$(DISK)"
	$(MAKE) "$(DISK)"

$(ISO): $(KERNEL) $(DISK) $(BUILD)/bin.stamp boot/grub/grub.cfg Makefile | wad $(BUILD)
	@set -eu; stage=$$(mktemp -d "$(BUILD)/iso.XXXXXX"); \
		trap 'rm -rf "$$stage"' EXIT; \
		mkdir -p "$$stage/root/boot/grub"; \
		cp "$(KERNEL)" "$$stage/root/boot/kernel.elf"; \
		if [ "$(GRUB_DEFAULT)" = desktop ] && [ -f "$(WAD)" ]; then \
			cp "$(WAD)" "$$stage/root/boot/doom.wad"; fi; \
		case "$(GRUB_DEFAULT)" in console|compact|desktop|serial) ;; *) exit 2;; esac; \
		sed 's/@GRUB_DEFAULT@/$(GRUB_DEFAULT)/' boot/grub/grub.cfg > "$$stage/root/boot/grub/grub.cfg"; \
		LC_ALL=C TZ=UTC SOURCE_DATE_EPOCH=1735689600 $(GRUB_MKRESCUE) \
			-d "$(GRUB_PLATFORM)" -o "$$stage/boot.iso" "$$stage/root" \
			-volid SYLLASLOPOS --modification-date=$(IMAGE_DATE) --set_all_file_dates $(IMAGE_DATE); \
		mv "$$stage/boot.iso" "$@"

check: $(KERNEL)
	$(GRUB_FILE) --is-x86-multiboot2 "$(KERNEL)"
	readelf -h -lW "$(KERNEL)"

test: check $(ISO)
	sha256sum "$(KERNEL)" "$(ISO)"
	$(PYTHON) tools/boot-check.py "$(BUILD)/boot.log" -- $(QEMU) $(QEMU_FLAGS) $(QEMU_HEADLESS)

$(OUT)/host-tests: kernel/host_tests.rs $(KERNEL_INPUTS) $(ABI_INPUTS) rust-toolchain.toml Makefile | $(OUT)
	$(ANNOTATE) --title host-tests-build -- $(RUSTC) --edition=2021 --test -C opt-level=1 \
		-C overflow-checks=on -C debug-assertions=on -o $@ $<

# With the WAD present, the DOOM test plays every map of the real data.
test-host: $(OUT)/host-tests | wad
	SYLLASLOP_WAD="$(WAD)" $(ANNOTATE) --title host-tests -- "$<"

# The desktop check runs here too, so CI, which runs test-console,
# covers the desktop without a workflow change.
test-console: $(ISO) test-host
	$(MAKE) BUILD="$(BUILD)/compact" OUT="$(OUT)" GRUB_DEFAULT=compact all
	$(MAKE) BUILD="$(BUILD)/recovery" OUT="$(OUT)" GRUB_DEFAULT=serial all
	$(ANNOTATE) --title console-check -- $(PYTHON) tools/console-check.py --output "$(BUILD)/screens" --iso "$(ISO)" \
		--resolution 1024x768x32 --qemu $(QEMU) $(if $(QEMU_BIOS),-bios "$(QEMU_BIOS)")
	$(ANNOTATE) --title console-check-compact -- $(PYTHON) tools/console-check.py --output "$(BUILD)/screens-compact" --iso "$(BUILD)/compact/syllaslopos.iso" \
		--resolution 800x600x32 --qemu $(QEMU) $(if $(QEMU_BIOS),-bios "$(QEMU_BIOS)")
	$(ANNOTATE) --title recovery-check -- $(PYTHON) tools/console-check.py --output "$(BUILD)/screens-recovery" --iso "$(BUILD)/recovery/syllaslopos.iso" \
		--qemu $(QEMU) $(if $(QEMU_BIOS),-bios "$(QEMU_BIOS)")
	$(MAKE) test-bench
	$(MAKE) test-desktop

# Each fatal fault halts the guest, so every kind gets its own boot. The
# recovery ISO checks the COM1 report; the default ISO checks the crash screen.
test-faults: $(ISO)
	$(MAKE) BUILD="$(BUILD)/recovery" OUT="$(OUT)" GRUB_DEFAULT=serial all
	@set -e; for kind in $(FAULTS); do \
		$(PYTHON) tools/console-check.py --output "$(BUILD)/faults/$$kind" \
			--iso "$(BUILD)/recovery/syllaslopos.iso" --fault $$kind \
			--qemu $(QEMU) $(if $(QEMU_BIOS),-bios "$(QEMU_BIOS)"); \
	done
	$(PYTHON) tools/console-check.py --output "$(BUILD)/faults/screen" --iso "$(ISO)" \
		--resolution 1024x768x32 --fault null --qemu $(QEMU) $(if $(QEMU_BIOS),-bios "$(QEMU_BIOS)")

# The desktop image boots the `desktop` GRUB entry. The check drives the real
# PS/2 keyboard and mouse and COM1 and captures the scanout.
# The second run gives the guest two CPUs, so programs also run on an AP.
test-desktop:
	$(MAKE) BUILD="$(BUILD)/desktop" OUT="$(OUT)" GRUB_DEFAULT=desktop all
	$(ANNOTATE) --title desktop-check -- $(PYTHON) tools/console-check.py --output "$(BUILD)/screens-desktop" --iso "$(BUILD)/desktop/syllaslopos.iso" \
		--desktop --disk "$(BUILD)/desktop/disk.img" --resolution 1024x768x32 --qemu $(QEMU) $(if $(QEMU_BIOS),-bios "$(QEMU_BIOS)")
	$(ANNOTATE) --title desktop-check-smp2 -- $(PYTHON) tools/console-check.py --output "$(BUILD)/screens-desktop-smp2" --iso "$(BUILD)/desktop/syllaslopos.iso" \
		--desktop --disk "$(BUILD)/desktop/disk.img" --resolution 1024x768x32 --qemu $(QEMU) $(if $(QEMU_BIOS),-bios "$(QEMU_BIOS)") -smp 2

# What system calls cost from ring 3, printed as BENCH lines: /bin/bench
# times 1,000 TIME calls and one frame sent a row at a time with FB_BLIT.
# The frame draws over the desktop, so it gets boots of its own, and the
# second has two CPUs, where CPU 0 serves the calls a program makes on the
# other. test-console runs this ahead of the desktop check.
test-bench:
	$(MAKE) BUILD="$(BUILD)/desktop" OUT="$(OUT)" GRUB_DEFAULT=desktop all
	$(ANNOTATE) --title bench -- $(PYTHON) tools/console-check.py --output "$(BUILD)/screens-bench" --iso "$(BUILD)/desktop/syllaslopos.iso" \
		--bench --disk "$(BUILD)/desktop/disk.img" --resolution 1024x768x32 --qemu $(QEMU) $(if $(QEMU_BIOS),-bios "$(QEMU_BIOS)")
	$(ANNOTATE) --title bench-smp2 -- $(PYTHON) tools/console-check.py --output "$(BUILD)/screens-bench-smp2" --iso "$(BUILD)/desktop/syllaslopos.iso" \
		--bench --disk "$(BUILD)/desktop/disk.img" --resolution 1024x768x32 --qemu $(QEMU) $(if $(QEMU_BIOS),-bios "$(QEMU_BIOS)") -smp 2

run: $(ISO)
	$(QEMU) $(QEMU_FLAGS) -display "$(QEMU_DISPLAY)" -monitor none -serial stdio -audiodev $(QEMU_AUDIO),id=snd

run-serial: $(ISO)
	$(QEMU) $(QEMU_FLAGS) $(QEMU_HEADLESS)

run-desktop:
	$(MAKE) BUILD="$(BUILD)/desktop" OUT="$(OUT)" GRUB_DEFAULT=desktop run

debug: $(ISO)
	$(QEMU) $(QEMU_FLAGS) $(QEMU_HEADLESS) -S -gdb tcp:127.0.0.1:1234

clean:
	rm -rf "$(BUILD)" "$(OUT)"
