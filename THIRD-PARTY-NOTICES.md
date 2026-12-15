# Third-party notices

Ferncove is MIT-licensed (see `LICENSE`). It is derived from the MiniAGI
project; credit and thanks to MiniAGI and its contributors. Bundled
third-party software keeps its own licenses.

| Component | Use in Ferncove | License / notice |
|---|---|---|
| Luanti 5.18.1 | Portable game engine bundled with the Recorder | LGPL-2.1-or-later; media under CC BY-SA and other licenses. Full text in the Recorder release `licenses/luanti-LICENSE.txt`; source: https://github.com/luanti-org/luanti |
| Mineclonia 0.124.1 | Game content bundled with the Recorder | GPL-3.0; media attribution in `licenses/mineclonia-LEGAL.md` and `licenses/mineclonia-CREDITS.md`; source: https://github.com/mineclonia/mineclonia |
| Arimo and Cousine fonts | Fonts shipped by Luanti | Apache-2.0 (text included in the Luanti license bundle) |
| Rust crates | Linked into Ferncove binaries | Their own open-source licenses; see each crate on https://crates.io. Run `cargo metadata` / `cargo-about` before redistribution if you need a complete license bundle. |
| Legacy Luanti mods | `miniagi_agent`, `miniagi_bridge`, `miniagi_recorder`, `miniagi_collector` | MIT, part of Ferncove. The `miniagi_*` identifiers are compatibility names kept for existing worlds, recordings and bridge schemas. |

## Data is not software

The MIT license covers Ferncove code, mods, documentation and assets. Gameplay
data that a contributor chooses to export is offered under the separate
Ferncove Data Grant (`apps/recorder/assets/DATA_GRANT.txt`), not under MIT.
Bundles exported by the earlier MiniAGI Collector keep their original
`MiniAGI-Data-Grant-1` text and hashes; Ferncove Review accepts both formats.

## Name clearance

No trademark or company-register clearance has been performed for the
Ferncove name. Domain and package availability can change at any time. The
project owner should complete a knockout search before commercial use or
merchandising.
