.DEFAULT_GOAL := all
.DELETE_ON_ERROR:

BUILD := build
RUSTC ?= rustc
GRUB_FILE ?= grub-file
GRUB_MKRESCUE ?= grub-mkrescue
GRUB_PLATFORM ?= /usr/lib/grub/i386-pc
GRUB_DEFAULT ?= console
QEMU_DISPLAY ?= gtk
KERNEL_INPUTS := $(wildcard kernel/*.rs kernel/user/*.rs kernel/console/*.rs kernel/desktop/*.rs kernel/doom/*.rs kernel/graphics/*.rs kernel/graphics/assets/*.outline kernel/desktop/assets/*.bin)
QEMU ?= qemu-system-x86_64
QEMU_BIOS ?=
# Interactive targets get 256M: a 1080p back buffer plus one full-screen
# application surface is about 16 MiB before anything else. 256M is also the
# identity-mapped limit (MAPPED_RAM in kernel/bootinfo.rs), so do not raise it
# without changing the boot tables.
QEMU_MEMORY ?= 256M
# `make test` and tools/console-check.py stay on the low-memory machine so
# that path keeps being tested.
QEMU_MEMORY_TEST ?= 128M
PYTHON ?= python3
# Freedoom Phase 1, fetched once and shared by every image and the host tests.
WAD ?= build/cache/freedoom1.wad
FAULTS := null ud de gp stack
# Passes output through; under GitHub Actions a failure also becomes
# check-run annotations carrying the errors.
ANNOTATE = $(PYTHON) tools/ci-annotate.py

ISO := $(BUILD)/syllaslopos.iso
KERNEL := $(BUILD)/kernel.elf
DISK := $(BUILD)/disk.img
IMAGE_DATE := 2025010100000000
# Recursive (=), so a target-specific QEMU_MEMORY (see `test`) takes effect.
QEMU_FLAGS = -machine pc-i440fx-7.2 -accel tcg -cpu qemu64 -m $(QEMU_MEMORY) \
	$(if $(QEMU_BIOS),-bios "$(QEMU_BIOS)") -boot d -cdrom "$(ISO)" -nic user,model=e1000 \
	-drive file="$(DISK)",format=raw,if=ide,index=0 -device AC97,audiodev=snd -audiodev none,id=snd \
	-no-reboot
QEMU_HEADLESS := -display none -monitor none -serial stdio

WIDE_PROFILES := 720 900 1080
# Widescreen profiles checked by `make test-profiles`: GRUB entry suffix and
# the resolution the desktop must report. 1080p stays manual for now.
PROFILE_MODES := 720=1280x720x32 900=1600x900x32

.PHONY: all icons wallpapers font roots wad check test test-host test-console test-faults test-desktop test-profiles run run-serial run-desktop run-desktop-720 run-desktop-900 run-desktop-1080 run-fullscreen-900 run-fullscreen-1080 debug clean
all: $(ISO)

$(BUILD):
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

$(BUILD)/boot.o: arch/x86_64/boot.S Makefile | $(BUILD)
	$(AS) --64 -o $@ $<

$(BUILD)/libkernel.a: kernel/main.rs $(KERNEL_INPUTS) rust-toolchain.toml Makefile | $(BUILD)
	$(ANNOTATE) --title kernel-build -- $(RUSTC) --edition=2021 --crate-name syllaslopos --crate-type staticlib \
		--target x86_64-unknown-none -C code-model=kernel -C relocation-model=static \
		-C opt-level=2 -C panic=abort -C codegen-units=1 -o $@ $<

$(KERNEL): $(BUILD)/boot.o $(BUILD)/libkernel.a arch/x86_64/linker.ld Makefile
	$(LD) -m elf_x86_64 -T arch/x86_64/linker.ld --gc-sections --no-undefined \
		--build-id=none --strip-debug --fatal-warnings -z max-page-size=0x1000 -o $@ $(filter %.o %.a,$^)
	$(GRUB_FILE) --is-x86-multiboot2 $@

# The FAT32 data disk. Rebuilt only when missing, so files saved inside
# SyllaslopOS survive rebuilds of the kernel; `make disk` starts over.
$(BUILD)/mkdisk: tools/mkdisk.rs kernel/storage/fat.rs kernel/storage/sample.rs
	mkdir -p "$(BUILD)"
	rustc --edition=2021 -O -o "$@" tools/mkdisk.rs

$(DISK): | $(BUILD)/mkdisk
	"$(BUILD)/mkdisk" "$(DISK)"

# Programs for ring 3 (user/bin/*.rs, see user/syl.rs), built for the bare
# x86-64 target and linked into the user window by user/link.ld.
USER_PROGRAMS := $(patsubst user/bin/%.rs,$(BUILD)/bin/%,$(wildcard user/bin/*.rs))

# Built for x86_64-unknown-linux-gnu, not -none: its precompiled core uses
# SSE, which ring 3 has (the kernel saves each program's registers).
# no_std; syl.rs supplies mem* and the linker is the toolchain's rust-lld.
USER_TARGET := x86_64-unknown-linux-gnu
USER_LLD := $(shell $(RUSTC) --print sysroot)/lib/rustlib/$(shell $(RUSTC) -vV | sed -n 's/^host: //p')/bin/rust-lld

$(BUILD)/bin/%: user/bin/%.rs user/syl.rs user/font.bin user/link.ld rust-toolchain.toml $(wildcard kernel/codec/*.rs)
	mkdir -p "$(BUILD)/bin"
	$(RUSTC) --edition=2021 --crate-name $* --target $(USER_TARGET) -C opt-level=2 \
		-C panic=abort -C relocation-model=static -C strip=symbols \
		-C linker=$(USER_LLD) -C linker-flavor=ld.lld -C link-arg=-static \
		-C link-arg=-Tuser/link.ld -C link-arg=--gc-sections -o $@ $<

.PHONY: programs
programs: $(USER_PROGRAMS)

# Put the programs in /bin on the disk (also on a disk kept from before).
$(BUILD)/bin.stamp: $(USER_PROGRAMS) $(BUILD)/mkdisk | $(DISK)
	"$(BUILD)/mkdisk" --install "$(DISK)" "$(BUILD)/bin"
	touch "$@"

.PHONY: disk
disk:
	rm -f "$(DISK)"
	$(MAKE) "$(DISK)"

$(ISO): $(KERNEL) $(DISK) $(BUILD)/bin.stamp boot/grub/grub.cfg Makefile | wad
	@set -eu; stage=$$(mktemp -d "$(BUILD)/iso.XXXXXX"); \
		trap 'rm -rf "$$stage"' EXIT; \
		mkdir -p "$$stage/root/boot/grub"; \
		cp "$(KERNEL)" "$$stage/root/boot/kernel.elf"; \
		case "$(GRUB_DEFAULT)" in desktop|desktop720|desktop900|desktop1080) \
			if [ -f "$(WAD)" ]; then cp "$(WAD)" "$$stage/root/boot/doom.wad"; fi;; esac; \
		case "$(GRUB_DEFAULT)" in console|compact|desktop|desktop720|desktop900|desktop1080|serial) ;; *) exit 2;; esac; \
		sed 's/@GRUB_DEFAULT@/$(GRUB_DEFAULT)/' boot/grub/grub.cfg > "$$stage/root/boot/grub/grub.cfg"; \
		LC_ALL=C TZ=UTC SOURCE_DATE_EPOCH=1735689600 $(GRUB_MKRESCUE) \
			-d "$(GRUB_PLATFORM)" -o "$$stage/boot.iso" "$$stage/root" \
			-volid SYLLASLOPOS --modification-date=$(IMAGE_DATE) --set_all_file_dates $(IMAGE_DATE); \
		mv "$$stage/boot.iso" "$@"

check: $(KERNEL)
	$(GRUB_FILE) --is-x86-multiboot2 "$(KERNEL)"
	readelf -h -lW "$(KERNEL)"

# CI boots the low-memory machine (QEMU_MEMORY_TEST), not the 256M default.
test: QEMU_MEMORY := $(QEMU_MEMORY_TEST)
test: check $(ISO)
	sha256sum "$(KERNEL)" "$(ISO)"
	$(PYTHON) tools/boot-check.py "$(BUILD)/boot.log" -- $(QEMU) $(QEMU_FLAGS) $(QEMU_HEADLESS)

$(BUILD)/host-tests: kernel/host_tests.rs $(KERNEL_INPUTS) rust-toolchain.toml Makefile | $(BUILD)
	$(ANNOTATE) --title host-tests-build -- $(RUSTC) --edition=2021 --test -C opt-level=1 \
		-C overflow-checks=on -C debug-assertions=on -o $@ $<

# With the WAD present, the DOOM test plays every map of the real data.
test-host: $(BUILD)/host-tests | wad
	SYLLASLOP_WAD="$(WAD)" $(ANNOTATE) --title host-tests -- "$<"

# The desktop check runs here too, so CI, which runs test-console,
# covers the desktop without a workflow change.
test-console: $(ISO) test-host
	$(MAKE) BUILD="$(BUILD)/compact" GRUB_DEFAULT=compact all
	$(MAKE) BUILD="$(BUILD)/recovery" GRUB_DEFAULT=serial all
	$(ANNOTATE) --title console-check -- $(PYTHON) tools/console-check.py --output "$(BUILD)/screens" --iso "$(ISO)" \
		--resolution 1024x768x32 --qemu $(QEMU) $(if $(QEMU_BIOS),-bios "$(QEMU_BIOS)")
	$(ANNOTATE) --title console-check-compact -- $(PYTHON) tools/console-check.py --output "$(BUILD)/screens-compact" --iso "$(BUILD)/compact/syllaslopos.iso" \
		--resolution 800x600x32 --qemu $(QEMU) $(if $(QEMU_BIOS),-bios "$(QEMU_BIOS)")
	$(ANNOTATE) --title recovery-check -- $(PYTHON) tools/console-check.py --output "$(BUILD)/screens-recovery" --iso "$(BUILD)/recovery/syllaslopos.iso" \
		--qemu $(QEMU) $(if $(QEMU_BIOS),-bios "$(QEMU_BIOS)")
	$(MAKE) test-desktop

# Each fatal fault halts the guest, so every kind gets its own boot. The
# recovery ISO checks the COM1 report; the default ISO checks the crash screen.
test-faults: $(ISO)
	$(MAKE) BUILD="$(BUILD)/recovery" GRUB_DEFAULT=serial all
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
	$(MAKE) BUILD="$(BUILD)/desktop" GRUB_DEFAULT=desktop all
	$(ANNOTATE) --title desktop-check -- $(PYTHON) tools/console-check.py --output "$(BUILD)/screens-desktop" --iso "$(BUILD)/desktop/syllaslopos.iso" \
		--desktop --disk "$(BUILD)/desktop/disk.img" --resolution 1024x768x32 --qemu $(QEMU) $(if $(QEMU_BIOS),-bios "$(QEMU_BIOS)")
	$(ANNOTATE) --title desktop-check-smp2 -- $(PYTHON) tools/console-check.py --output "$(BUILD)/screens-desktop-smp2" --iso "$(BUILD)/desktop/syllaslopos.iso" \
		--desktop --disk "$(BUILD)/desktop/disk.img" --resolution 1024x768x32 --qemu $(QEMU) $(if $(QEMU_BIOS),-bios "$(QEMU_BIOS)") -smp 2

# Boot each widescreen GRUB entry on the 256M machine and check the desktop
# reports, and the screendump has, the requested resolution. Not part of
# test-console or ci.yml yet: run it by hand until the profiles are verified.
test-profiles:
	@set -e; for entry in $(PROFILE_MODES); do \
		name=$${entry%%=*}; mode=$${entry#*=}; \
		$(MAKE) BUILD="$(BUILD)/desktop$$name" GRUB_DEFAULT=desktop$$name all; \
		$(ANNOTATE) --title profile-check-$$name -- $(PYTHON) tools/profile-check.py \
			--output "$(BUILD)/screens-desktop$$name" --iso "$(BUILD)/desktop$$name/syllaslopos.iso" \
			--disk "$(BUILD)/desktop$$name/disk.img" --resolution $$mode --memory "$(QEMU_MEMORY)" \
			--qemu $(QEMU) $(if $(QEMU_BIOS),-bios "$(QEMU_BIOS)"); \
	done

run: $(ISO)
	$(QEMU) $(QEMU_FLAGS) -display "$(QEMU_DISPLAY)" -monitor none -serial stdio

run-serial: $(ISO)
	$(QEMU) $(QEMU_FLAGS) $(QEMU_HEADLESS)

run-desktop:
	$(MAKE) BUILD="$(BUILD)/desktop" GRUB_DEFAULT=desktop run

# Widescreen desktop in a normal QEMU window: make run-desktop-900
# (also -720 and -1080). Each profile has its own build folder because the
# GRUB default is baked into the ISO.
run-desktop-720 run-desktop-900 run-desktop-1080: run-desktop-%:
	$(MAKE) BUILD="$(BUILD)/desktop$*" GRUB_DEFAULT=desktop$* run

# Fullscreen host window. Host fullscreen and guest resolution are separate:
# a fullscreen window around a guest smaller than the monitor is scaled, which
# softens the pixels. Use -1080 on a 1920x1080 monitor for a 1:1 image and
# -900 for development on a larger or HiDPI screen.
run-fullscreen-900:
	$(MAKE) BUILD="$(BUILD)/desktop900" GRUB_DEFAULT=desktop900 QEMU_DISPLAY=gtk,full-screen=on run

run-fullscreen-1080:
	$(MAKE) BUILD="$(BUILD)/desktop1080" GRUB_DEFAULT=desktop1080 QEMU_DISPLAY=gtk,full-screen=on run

debug: $(ISO)
	$(QEMU) $(QEMU_FLAGS) $(QEMU_HEADLESS) -S -gdb tcp:127.0.0.1:1234

clean:
	rm -rf "$(BUILD)"
