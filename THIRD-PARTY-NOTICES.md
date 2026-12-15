# Third-party notices

Ferncove is MIT-licensed (see `LICENSE`). It is derived from the MiniAGI
project (MIT, Copyright (c) 2026 Alexey Borsky); credit and thanks to MiniAGI
and its contributors. Bundled third-party software keeps its own licenses.

| Component | Use in Ferncove | License / notice |
|---|---|---|
| Luanti 5.18.1 | Portable game engine bundled with the Recorder | LGPL-2.1-or-later for code; media under CC BY-SA 3.0/4.0, CC BY 4.0 and other licenses. Notices are in the Recorder release `licenses/luanti-LICENSE.txt`; full license texts: https://www.gnu.org/licenses/old-licenses/lgpl-2.1.html and https://creativecommons.org/licenses/ ; source: https://github.com/luanti-org/luanti |
| Mineclonia 0.124.1 | Game content bundled with the Recorder | GPL-3.0-or-later for code (Recorder release `licenses/mineclonia-LICENSE.txt`); media under CC BY-SA 3.0/4.0, CC BY 4.0 and CC0, attributed in `licenses/mineclonia-LEGAL.md` and `licenses/mineclonia-CREDITS.md`; source: https://github.com/mineclonia/mineclonia |
| Arimo and Cousine fonts | Fonts shipped with Luanti in the Recorder | SIL Open Font License 1.1 (Copyright 2018 The Noto Project Authors); license files `luanti/fonts/Arimo-LICENSE.txt` and `luanti/fonts/Cousine-LICENSE.txt` in the Recorder release |
| DroidSansFallbackFull font | Font shipped with Luanti in the Recorder | Apache-2.0 (Copyright 2012 The Android Open Source Project); notice `luanti/fonts/DroidSansFallbackFull-LICENSE.txt` in the Recorder release; license text: https://www.apache.org/licenses/LICENSE-2.0 |
| Rust crates (including GUI crates and their embedded default fonts) | Linked into Ferncove binaries | Their own open-source licenses; see each app's `Cargo.lock` and https://crates.io. A consolidated license bundle is not yet shipped with the packages; generate one with `cargo-about` before redistribution if you need a complete crate license bundle. |
| Ferncove Luanti mods | `ferncove_observer` plus the legacy `miniagi_agent`, `miniagi_bridge`, `miniagi_recorder`, `miniagi_collector` | MIT, part of Ferncove. The `miniagi_*` identifiers are compatibility names kept for existing worlds, recordings and bridge schemas. |

## Data is not software

The MIT license covers Ferncove code, mods, documentation and assets. Gameplay
data that a contributor chooses to export is offered under the separate
Ferncove Data Grant (`apps/recorder/assets/DATA_GRANT.txt`), not under MIT.
Bundles exported by the earlier MiniAGI Collector keep their original
`MiniAGI-Data-Grant-1` text and hashes; Ferncove Review accepts both formats.
Datasets, recorded runs, reference checkpoints and exported bundles are not
included in this repository; datasets are hosted externally.

## Third-party license texts

MiniAGI (MIT License, Copyright (c) 2026 Alexey Borsky):

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.

## Name clearance

No trademark or company-register clearance has been performed for the
Ferncove name. Domain and package availability can change at any time. The
project owner should complete a knockout search before commercial use or
merchandising.
