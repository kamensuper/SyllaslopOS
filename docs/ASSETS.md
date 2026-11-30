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
