# Desktop assets

Every image the desktop shows is bundled in the kernel. Nothing is fetched
at run time.

## Icons: Tango Desktop Project

| Icon | Original file (Tango 0.8.90) | Used for |
| --- | --- | --- |
| computer | apps/utilities-system-monitor | System Monitor ("Computer" on the desktop) |
| terminal | apps/utilities-terminal | Terminal |
| calculator | apps/accessories-calculator | Calculator |
| clock | actions/appointment-new | Clock |
| appearance | apps/preferences-desktop-wallpaper | Appearance |
| about | status/dialog-information | About Syllaslop |
| games | categories/applications-games | DOOM |
| restart | actions/view-refresh | Restart |
| shutdown | actions/system-shutdown | Shut Down |

- **Source:** the Debian `tango-icon-theme` 0.8.90-11 package, `/usr/share/icons/Tango/{16x16,32x32}`.
- **Licence:** public domain. The Tango Desktop Project released its icons into the public domain from version 0.8.90 onward.
- **Changes:** none to the artwork. The files are renamed under `assets/icons/tango/`, and `tools/bake-icons.py` converts them to straight-alpha RGBA in `kernel/desktop/assets/icons.bin`. Run `make icons` after changing them.

### Why Tango

| Candidate | Verdict |
| --- | --- |
| Tango | Chosen. One hand-drawn family with consistent lighting and perspective, drawn separately at 16 and 32 px so it stays readable small. Public domain, and ships as PNGs that need no vector rasteriser |
| Haiku (HVIF) | The best match for the look, but HVIF needs its own renderer or a build-time converter. It's a good candidate for a later pass, under MIT |
| Papirus, elementary | Flat or outline styles that clash with the bevelled kit. GPL |
| Oxygen | Dimensional, but heavy and photographic at 16 px. LGPL |

## Syllaslop emblem

The ringed planet logo is drawn from shapes in `desktop/canvas.rs`
(`emblem`) and is original to this project.

## Fonts

DejaVu Sans Mono outlines, baked by `tools/bake-outlines.py`. See
`kernel/graphics/assets/DejaVu-LICENSE.txt`.

## Wallpapers

Deep Ocean, Dusk and Classic Teal are gradients computed in
`desktop/canvas.rs`. They have no artwork and no typography.

## Photographic wallpapers

Source photos live in `assets/wallpapers/` (1600-1920 px JPEG renditions
fetched from Wikimedia Commons). `tools/bake-wallpapers.py` (`make
wallpapers`, needs Pillow) crops each to 4:3, resizes it to 1024x768 and
reduces it to its own 256-colour palette with Floyd-Steinberg dithering,
writing `kernel/desktop/assets/wall-<name>.bin` (`SWP1`, u16 width, u16
height, 768-byte palette, one index per pixel; 769 KiB each). The kernel
scales them at draw time (Fill, Fit, Stretch, Center, Tile; Appearance ->
Theme -> Desktop background).

| File | Subject | Author | License | Source |
|------|---------|--------|---------|--------|
| `orion.jpg` | Orion Nebula, Hubble 2006 mosaic | NASA, ESA, M. Robberto (STScI/ESA) and the Hubble Space Telescope Orion Treasury Project Team | Public domain (NASA/ESA Hubble material; credit NASA, ESA, STScI) | https://commons.wikimedia.org/wiki/File:Orion_Nebula_-_Hubble_2006_mosaic.jpg |
| `tatra.jpg` | Mountain lake (Strbske Pleso, High Tatras) | Aleksandra Boguslawska | CC0 1.0 (published on Unsplash 2014, before its 2017 licence change) | https://commons.wikimedia.org/wiki/File:Mountain_lake_(Unsplash).jpg |
| `boundary.jpg` | Dark sunset over Boundary Waters | Dan Carlson | CC0 1.0 (published on Unsplash 2016, before its 2017 licence change) | https://commons.wikimedia.org/wiki/File:Dark_sunset_over_Boundary_Waters_(Unsplash).jpg |

Also considered and not bundled: Hubble's Cat's Eye Nebula (mostly black
at desktop size) and a NARA photo of Lake Tahoe at dusk (Commons served
only the TIFF master, which the fetch could not resize).

## Interface font

`assets/fonts/DejaVuSans.ttf` and `DejaVuSans-Bold.ttf` (DejaVu Fonts 2.37,
Bitstream Vera licence plus public-domain DejaVu changes; full text in
`assets/fonts/LICENSE-DejaVu.txt`, copied from Debian's fonts-dejavu-core).
`tools/bake-font.py` (`make font`, needs Pillow) rasterizes ASCII 32-126 at
12 px with anti-aliasing into `kernel/desktop/assets/sans.bin` (about 14
KiB for both weights). Labels, buttons, menus, window titles and dialog
text use it; the Terminal, the Editor's text and the address field keep the
monospace console font because they are laid out in character columns.

## Image Viewer icons and sample pictures

`imagefile` (Tango mimetypes/image-x-generic) and `viewer` (Tango
categories/applications-graphics) were added to the baked icon table from
the same public-domain Tango 0.8.90 package (Debian tango-icon-theme
0.8.90-11); see `assets/icons/tango/SOURCES.txt`.

`assets/pictures/Orion Nebula.png` and `High Tatras.png` are 800x600 PNG
renditions of the bundled wallpaper photos above (same authors and
licences). `tools/mkdisk.rs` writes them to the disk's `Pictures` folder;
they are not part of the kernel image.

## Music

`assets/music/Orbit Lounge.mod` is an original 4-channel ProTracker module
written for SyllaslopOS by `tools/make-mod.py`: its five instruments are
synthesized in the script (no sampled audio from elsewhere) and its
patterns are composed there, so it is released under CC0. The module is
written to the disk's `Music` folder by `tools/mkdisk.rs`; it is not part
of the kernel image. Rebuild it with `python3 tools/make-mod.py`.

## Trusted root certificates (HTTPS)

`assets/roots/cacert.pem` is curl's extract of Mozilla's CA certificate
store ("Certificate data from Mozilla as of: Thu Nov 5 04:12:01 2026 GMT",
118 roots), from https://curl.se/ca/cacert.pem. The certificate data comes
from Mozilla's NSS `certdata.txt` and is distributed under the Mozilla
Public License 2.0 (https://www.mozilla.org/MPL/2.0/). `tools/bake-roots.py`
(`make roots`) keeps only each root's subject name and public key in
`kernel/net/assets/roots.bin` (about 54 KiB), which `kernel/net/x509.rs`
uses as the trust anchors for every HTTPS connection. Update by replacing
cacert.pem and running `make roots`.

`kernel/net/testdata/chains/*.bin` are certificate chains served by
www.wikipedia.org, example.com, github.com and www.google.com on
2026-12-01, kept as test fixtures (public certificates).
