# Ferncove Recorder — design direction, screens, and microcopy

**Version:** 1.0 · December 2026
**Deliverable:** a calm, Windows-first desktop client that lets ordinary people contribute human gameplay data to the Ferncove project (Luanti + Mineclonia).

| File | What it is |
|---|---|
| `mockup.html` | Self-contained static mockup: visual direction board + every screen and state in one scrollable page. No JavaScript, no external fonts, images, or CDN. Open it directly in any modern browser. |
| `README.md` | This document: rationale, tokens, screen map, wireframes, exact microcopy, interaction rules, and what to avoid. |

Nothing outside `ferncove/apps/recorder/design/` was touched.

---

## 1. The product in one paragraph

Ferncove Recorder is not a game launcher. It is a small, quiet Windows app that does one job: it records how a person plays Luanti + Mineclonia so a small AI can learn from real human play, keeps that recording safely on their PC, and — only if they choose — lets them share it. There are no tasks, goals, timers, routes, scores, streaks, friends, servers, mod lists, or news feeds. **Play however you want.**

**What "recording" means.** It is not screen capture, video, or audio. The recorder logs gameplay rows 20 times a second (position, look, controls, health, inventory, hotbar and so on) plus a 48 × 27 semantic depth view and a 16 × 16 × 16 block sample 5 times a second — coarse descriptions of nearby blocks and creatures, not screenshots. It never records the screen, microphone, camera, chat, logs, the world save, or the display name. All user-facing copy reflects this, per `ferncove/apps/recorder/assets/PRIVACY.txt` and `DATA_GRANT.txt`.

**Two sharing variants, one design.** The brief asks for export *and* upload, and the mockup covers both. The current v1 backend (`ferncove/apps/recorder`) is local-first and contributes through an exported `.zip` bundle under the Ferncove Data Grant (consent dialog **E0**, confirmation **E0-done**); it has no upload service yet. The upload path (**E1–E4**) is the upload-enabled variant, ready for when an endpoint exists. The `#share` section in `mockup.html` and §10 below state which build shows what.

The entire user journey is six beats:

1. **Welcome** — one screen, one unticked consent box, one display-name field.
2. **Home** — one obvious action: play a new world, or continue the saved one.
3. **Play** — the game runs in its own window; Ferncove Recorder becomes a small companion: `Recording` · `Stop & Save` · `Hide`.
4. **Stop & Save** — one confirmation, then three real steps: world saved → recording finished → recording checked.
5. **Result** — an honest Good / Has a note / Couldn't use screen. Everything is already safe on this PC.
6. **Share (optional)** — see exactly what would be shared; export a bundle with a Data Grant consent (E0), upload when the service exists, or keep it private. Delete is always one visible step away.

---

## 2. Design principles

1. **Local first, visibly.** Every session exists on this PC before any sharing is offered. The trust line *"Saved on this PC first. Nothing is shared unless you choose."* appears on Home; the companion says *"Saved on this PC as you play."*; every result shows where the session lives.
2. **One decision per screen.** Each screen has a single visually heaviest action (Pine green). Secondary paths are quiet but never hidden. Nothing competes with the next step.
3. **The game is the exciting part.** The app never imitates a game UI, never adds launcher chrome, and never overlays the play area. While playing it shrinks to a 346 × 181 px companion with two buttons.
4. **Plain words, short sentences.** *Session, world, share, on this PC.* Never *shard, JSONL, take, epoch, BC dataset, ingest, finalize.* Technical detail exists only behind an optional disclosure for the curious.
5. **Honest states.** Real steps, real bytes, real ETAs; if the rate is unknown, say *"Checking your connection…"* instead of guessing. No fake bars, fake urgency, or fake social proof.
6. **Consent is an action, not a default.** The setup checkbox is unticked; the primary button stays disabled until name + consent are both present. Upload is a separate, explicit click per session, and creating an export bundle asks for the Ferncove Data Grant on its own unticked checkbox (E0). Not sharing is never framed as losing something.

---

## 3. Visual direction

### 3.1 Mood

*A Saturday morning with nowhere to be.* Think a well-made notes app or e-reader — warm paper, deep pine green, soft cream illustration, generous whitespace, no gradients-as-decoration, no dark chrome, no glow. The only saturated colour on most screens is the single next step. The one animated element during play is a slow, gentle terracotta pulse on the Recording dot; everything else is still.

| Keyword | Meaning in the UI |
|---|---|
| Quiet | Motion only when something is really happening (recording pulse, real progress, a spinner while waiting). |
| Warm | Paper `#FAF8F3` and sand `#F1EDE4` instead of stark white and cold grey; cream block-sprout illustration. |
| Plain-spoken | Everyday words; helper text explains the *why* in one line. |
| Yours | Local-first layout; Share, Export, and Delete sit side by side with equal dignity. |

### 3.2 Window, grid, DPI

| Property | Value |
|---|---|
| Default window | **900 × 600** logical px (content shown at exactly this size in `mockup.html`) |
| Minimum window | 820 × 560; resizable up to any size, content centred, max content width 860 |
| Title bar | **Native Windows title bar** in production (34 px equivalent shown in mockup) — keeps Snap, high-contrast themes, Narrator, and window controls native |
| App bar | 52 px, 26 px side margins, brand + three tabs (`Home`, `Contributions`, `Settings`) + display-name chip; flow screens (Saving, Result, Share) show brand + name only |
| Page body | 14–16 px top padding, 26 px sides, 12–14 px bottom; flex column that fills the window without scroll at 900 × 600 |
| Grid | 12-column mental model; real layouts use flex + 2-column splits (`1fr 312px` on Share, `418px 1fr` on Welcome) |
| Base spacing | 4 px → 4, 8, 12, 16, 20, 24, 32, 40 |
| DPI | Everything vector/CSS; text sizes in logical px; Per-Monitor-V2 DPI awareness; layouts verified at 100–200 % scaling (same logical layout, crisp glyphs, 1px hairlines snap to device pixels) |
| Native title | Mockup draws a 34 px title bar strip purely to show the 900 × 600 frame; production uses the OS title bar and window controls |
| Scroll | No screen scrolls at 900 × 600. Only Settings → About (if content grows) or the agreement dialog may scroll internally |

### 3.3 Colour palette

All text/background pairs used for text meet **WCAG AA (≥ 4.5:1)**; ratios below are approximate sRGB contrast values. Status is always paired with an icon and a word, never colour alone.

#### Core surfaces and text

| Token | Hex | Role |
|---|---|---|
| `--paper` | `#FAF8F3` | App background (warm off-white) |
| `--surface` | `#FFFFFF` | Cards, sheets, dialogs, inputs |
| `--sand` | `#F1EDE4` | Title bar, insets, saved-location strip, wells |
| `--sand-2` | `#ECE8DE` | Disabled button fill, neutral chips |
| `--line` | `#E4DFD3` | Hairlines, row dividers, card borders |
| `--line-strong` | `#CCC5B5` | Input borders, secondary button borders |
| `--ink` | `#1C2621` | Headings, primary text (14.6:1 on paper) |
| `--ink-2` | `#3F4D46` | Body copy, helper statements (8.4:1 on paper) |
| `--ink-3` | `#5F6D66` | Captions, metadata (5.1:1 on paper, 4.7:1 on sand) |

#### Action

| Token | Hex | Role |
|---|---|---|
| `--accent` (Pine) | `#235C43` | Primary button, logo square (7.8:1 with white text; 7.4:1 on paper) |
| `--accent-hover` | `#1C4C37` | Primary hover |
| `--accent-press` | `#163E2D` | Primary pressed |
| `--accent-ink` | `#17402F` | Links, active nav text, text on Pine-soft (9.9:1 on `#E6F0EA`) |
| `--accent-soft` | `#E6F0EA` | Active nav pill, statement strips, icon tiles |
| `--accent-line` | `#C9DDD0` | Borders of soft callouts, "continue" card edge |
| `--cream` | `#F8F2E2` | Text/buttons on dark Pine surfaces |
| `--focus` | `#2E6B50` | 2 px focus ring outside a 2 px paper gap (plus 3 px `rgba(35,92,67,.2)` halo on inputs) |

#### Hero / dark surfaces

| Token | Hex | Role |
|---|---|---|
| `--pine-hero` | `linear-gradient(135deg, #28654A 0%, #21573F 58%, #1B4935 100%)` | Home hero card, mockup cover |
| `--welcome-tint` | `linear-gradient(180deg, #EEF5F0 0%, #E3EFE7 100%)` | Welcome left panel |
| `--hero-body` | `#D5E4DA` | Body text on Pine hero |
| `--sun` | `#F5DFAE` | Illustration sun / cream-yellow accent only |

#### Status (text on tinted background)

| Meaning | Text / icon | Background | Tint border | Contrast |
|---|---|---|---|---|
| Good · Shared · Looks good · success | `--ok` `#1B6E45` | `--ok-bg` `#E7F3EC` | `--ok-line` `#BFDCCB` | 5.5:1 |
| Has a note · warning · paused attention | `--warn` `#8A5210` | `--warn-bg` `#FBF1E1` | `--warn-line` `#EAD4B0` | 5.7:1 |
| Couldn't use · error · destructive | `--err` `#A23A32` | `--err-bg` `#FBEAE7` | `--err-line` `#EFC9C4` | 5.6:1 |
| Offline · informational | `--info` `#39597A` | `--info-bg` `#EAF1F6` | `--info-line` `#C9DAE8` | 6.4:1 |
| Recording (only) | `--rec` `#AE442E` | `--rec-bg` `#FBEDE9` | `--rec-line` `#EFC7BC` | 5.0:1 (dot `#C2543A`, graphics only) |
| Disabled button | `#5C6962` | `#ECE8DE` | `#DDD7CA` | 4.7:1 — readable, clearly inactive |

Destructive fill (only in the delete dialog's confirm button): background `--err` `#A23A32`, white text (6.1:1). Danger text on white: `#A23A32` (5.9:1).

**Banners:** Offline banner text `#2C4863` on `#EAF1F6`; warning banner text `#70400C` on `#FBF1E1`; error banner text `#842C25` on `#FBEAE7` (all ≥ 6:1).

**Dark theme:** v1 ships light-first, following Windows light appearance. Dark mode is deliberately deferred so the first release has one carefully tested contrast set. If added later, keep the same token names and map: paper `#121712`, surface `#19201B`, sand `#202823`, ink `#ECF1EC`, ink-2 `#C2CCC5`, ink-3 `#93A199`, accent `#6FB48F` with dark text `#0F241A`, line `#2C3831`, and the same five status hues lightened for dark backgrounds.

### 3.4 Typography

**Font stack (no web fonts, no CDN):**
`"Segoe UI Variable Display"` for headings → `"Segoe UI Variable Text"` for body → `"Segoe UI"` → `system-ui, -apple-system, "Helvetica Neue", Arial, sans-serif`.
**Monospace** (receipt codes, file sizes, technical details only): `ui-monospace, "Cascadia Mono", Consolas, "Liberation Mono", monospace`.

| Role | Size / line-height | Weight | Tracking | Example |
|---|---|---|---|---|
| Display (Welcome H1) | 30 / 35 px | 700 | −0.03em | *Play normally. Help a small AI learn.* |
| Heading (screen H1) | 22 / 28 px | 700 | −0.025em | *Saved and ready to share.* |
| Title (card H2) | 16–20 / 22–26 px | 700 | −0.02em | *Start a new world* |
| Row / button title | 13.5–14 / 19–20 px | 600 | −0.005em | *Continue playing* |
| Body | 14 / 21 px (lead 13.5 / 20) | 400 | 0 | *The game opens in its own window.* |
| Small | 12.5 / 18 px | 400 | 0 | *A first name or nickname is fine.* |
| Helper / tiny | 12 / 16.5 px · 11.5 / 16 px | 400 | 0 | *No account, password, or email.* |
| Label / section | 13 / 18 px | 600 | 0 | *What should we call you?* |
| Overline (rare) | 10.5–11 / 14 px caps | 700 | +0.09em | *WHAT GETS SENT* (used sparingly; not on primary copy) |
| Data / receipt | 12–12.5 / 16 px mono | 600 | +0.03em | `MC-7K4P-2QX9` |

Rules: only weights 400 / 600 / 700; no light text; body copy never below 12.5 px; tabular numerals (`font-variant-numeric: tabular-nums`) on all counts, sizes, and percentages; no italics except occasional quoted UI strings in documentation.

### 3.5 Spacing, radius, elevation

| Radius | Use |
|---|---|
| 6–7 px | Checkbox, receipt chip inner, small icon tiles in illustration |
| 8 px | Inputs, smallest buttons, nav items, context close button |
| 10 px | Standard buttons, insets, banners' inner strips, segments |
| 11–12 px | Large buttons, banners, icon tiles, thumbnails |
| 14 px | Cards, list containers, 900 × 600 window corners, toast |
| 16 px | Companion window, dialogs, Home hero, illustration tiles |
| 999 px | Chips, progress bars, phone-style tails |

| Shadow | Value | Use |
|---|---|---|
| Rest | `0 1px 2px rgba(28,38,33,.05)` | Cards, inputs, list containers |
| Lift | `0 6px 16px -6px rgba(28,38,33,.12), 0 1px 2px rgba(28,38,33,.05)` | Menus, hover-lifted chips |
| Float | `0 24px 48px -14px rgba(16,32,26,.32), 0 3px 10px rgba(16,32,26,.12)` | Recording companion, toast, dialogs |
| Hero | `0 14px 26px -18px rgba(20,54,39,.6)` | Home hero card only |

Surfaces rely on contrast + hairline first; shadow is reserved for things that genuinely float above other content.

### 3.6 Iconography & illustration

- **Icons:** original inline SVG on a 20 × 20 grid, 1.7 px stroke, round caps and joins; sizes 13 / 14 / 16 / 18 / 20 / 26 px. Only dots, the logo, and the block-sprout artwork are filled. No emoji, no icon font, no third-party icon set.
- **Icon set:** check, x, plus, play, arrows, alert, info, folder, upload (arrow-up-from-tray), export (tray + arrow), cloud-off, trash, shield, lock, receipt, hide-to-tray, retry, external, screen, controls (plus in a rounded square), mic-off, world cube, gear, play-circle, tray.
- **Logo:** rounded Pine square with a cream sprout (two leaves), 24 px in the app bar; reverse cream version on dark Pine.
- **Illustration:** two original flat vector motifs — a **cream isometric block with a sprout** (Home hero, mockup cover) and a **stylised block meadow** for the game-window placeholder (trees, stepped hills, pond, generic 9-slot hotbar) plus the small **world thumbnail**. Everything is built from rects, simple paths, and gradients in the palette. No Luanti/Mineclonia textures, no Minecraft assets, no game logos, no stock art.
- **Status glyphs:** tick = good/complete, triangle-alert = note, x = couldn't use, cloud-off = offline, solid terracotta dot with soft pulse ring = recording.

### 3.7 Motion

| Token | Duration / easing | Use |
|---|---|---|
| `fast` | 140 ms ease-out | Hover, pressed, focus transitions |
| `standard` | 200 ms ease-out (fade + 6 px rise) | Step transitions, dialogs, banners, list insertion |
| `bar` | 180 ms linear | Progress bar width updates when real values change |
| `pulse` | 2.4 s ease-in-out infinite | Recording dot ring only (scale .86→1.22, opacity .85→.25) |
| `spin` | 1.1 s linear infinite | Only when waiting on an unknown duration (checking step, save, connecting) |

No bounce, no confetti, no shimmer skeletons, no animated counters, no progress bars that move without real data. `prefers-reduced-motion`: pulses and spinners freeze into static rings, transitions collapse to instant.

### 3.8 Accessibility & keyboard

- **Targets:** 36 px buttons, 42 px primary actions, 20 px checkbox, 26 px minimum inline controls, 26–30 px compact list buttons (desktop density; 24 px is the WCAG 2.2 minimum and no interactive target is smaller).
- **Focus:** always visible — 2 px paper gap + 2 px `#2E6B50` ring (inputs also get a 3 px `rgba(35,92,67,.2)` halo + accent border). Never remove focus rings; use `:focus-visible` so mouse clicks stay clean.
- **Order:** DOM order = visual order on every screen: skip-to-content → app bar → page content → footer actions. No positive `tabindex`.
- **Dialogs:** focus trap, `Esc` = safe action (Keep playing / Keep it / Close), focus returns to the invoking control. Destructive dialogs initialise focus on the safe choice.
- **Checkbox:** real `<input type="checkbox">` styled with a 20 px box; `Space` toggles. The agreement link is a separate focus stop that does not toggle consent.
- **Live regions:** companion status, saving steps, upload progress, and toasts use polite `aria-live`; errors use `role="alert"`. Announce milestones, not every byte ("Uploading, 46 percent" only on pause or every 10 %).
- **Contrast:** text ≥ 4.5:1, large/UI glyphs ≥ 3:1, disabled labels kept readable, no information by colour alone.
- **Zoom / DPI:** Windows text scaling and display scaling both supported; layouts hold at 125–200 %. Long strings (display names, paths, world names) truncate with tooltip, never overlap controls.
- **Screen reader names:** "Stop & Save, button — stops recording and saves your session"; companion announces "Recording, Wren's Meadow, saved on this PC"; progress: "Checking your recording, 64 percent".
- **Global hotkeys:** none by default (no conflicts with gameplay). The companion is reachable with `Alt+Tab` / taskbar / tray icon.

---

## 4. Screen map

Every full screen below is a 900 × 600 window in `mockup.html`; specimens (dialogs, banners, companion states, design board) are shown at natural size.

| ID | Screen / state | Mockup anchor | Purpose | Primary action | Other actions / exits |
|---|---|---|---|---|---|
| — | Visual direction board | `#direction` | Mood, palette, type, shape, motion, icons, components | — | — |
| **A1** | Welcome & consent — empty | `#a1` | First run: explain recording, name, consent | *Agree & continue* (disabled) | Close window (exits, nothing saved) |
| **A2** | Welcome & consent — ready | `#a2` | Same, name filled + consent ticked, focus ring shown | *Agree & continue* (enabled) | Agreement link |
| **A3** | Plain-language agreement dialog | `#a3` | Full consent text in plain words | *Close* | X, Esc |
| **B1** | Home — first time, empty | `#b1` | One invitation to play; empty contributions explained | *Play a new world* | Nav: Contributions, Settings |
| **B2** | Home — returning, offline | `#b2` | Continue world / new world; recent contributions; offline banner | *Continue playing* | *New world*, Share/Receipt/Review per row, *See all* |
| — | Banners (offline / warning / error) | `#b-banners` | One pattern for all inline messages | Error's *Try again* link | — |
| **B3** | Contributions — all sessions | `#b3` | Local library; share, export, review, delete | Contextual: *Share* / *Review* / *Check again* | *Export*, *Delete*, *Receipt*, filters, *Open sessions folder* |
| **B4** | Delete confirmation (local-only & shared) | `#b4` | Plain consequences, safe default | *Keep it* (initial focus) | *Delete from this PC*, Esc, X |
| **C1** | Recording companion over the game | `#c1` | What the user sees while playing (game in its own window) | *Stop & Save* | *Hide* (to tray), game controls |
| — | Companion states: opening, game closed, saving, hidden toast | `#c-states` | Edge states for the companion | *Finish & check* / *Cancel* | *Open game again* |
| **C2** | Stop & Save confirmation | `#c2` | Confirm stopping; reassure world stays saved | *Stop & Save* (or *Keep playing* when opened from companion) | *Keep playing*, Esc, X |
| **D0** | Finishing your session — checking | `#d0` | Three real steps with real progress | None (safe to close; resumes next launch) | Close window |
| — | D0-err Saving interrupted | `#d0-fail` | Recoverable save failure | *Try again* | *Open session folder* |
| **D1** | Validation — Good | `#d1` | Confirms session is safe and complete | *Share this session* | *Export a bundle*, *Done — keep it on this PC*, *Open folder* |
| **D2** | Validation — Warning (has a note) | `#d2` | Saved, usable, one honest note | *Share this session* | *Export a bundle*, *Done — keep it on this PC*, *Open folder* |
| **D3** | Validation — Failed | `#d3` | Can't use this recording; world safe, nothing deleted | *Done* | *Try checking again*, *Delete this session…*, *Open folder* |
| **E1** | Share — ready (upload-enabled variant) | `#e1` | Show exactly what would be sent; opt-in upload | *Upload session* | *Export a bundle…*, *Delete from this PC…*, back link |
| **E2** | Share — uploading (upload-enabled variant) | `#e2` | Real bytes + honest ETA; cancel + pause promise | *Cancel upload* | Back link; app stays usable |
| **E3** | Share — uploaded (upload-enabled variant) | `#e3` | Thank-you, receipt code, removal path | *Done* | *Ask to remove this session*, *Export a bundle…*, *Delete from this PC…* |
| **E4** | Share — offline (upload-enabled variant) | `#e4` | Upload waits; export still works; nothing lost | *Try again* (secondary) | *Export a bundle…* (works offline), *Delete from this PC…* |
| **E0** | Export bundle — Data Grant consent (current v1 path) | `#e0` | Say what's inside and what isn't; consent to the Data Grant | *Export bundle…* (enabled after consent) | *Cancel*, Esc, X |
| **E0-done** | Bundle saved (current v1 path) | `#e0` | Bundle ID + file name; no forced next step | *Done* | *Open folder*, X |
| **F1** | Settings | `#f1` | Name, local storage, agreement, removal, About link | *Save* (contextual) | *Open folder*, *Change…*, *Manage sessions*, *Read*, *Remove…*, *About & privacy →* |
| **F2** | About & privacy | `#f2` | What the app is and never does; credits; updates | *Open* links | *Check now*, *View*, *← Settings* |
| — | Guardrails & closing flow | `#guardrails` | Always / Never rules; close-during-recording path | — | — |

---

## 5. Wireframes

Block diagrams of the 900 × 600 frames. Specimens/dialogs are described in the screen map and mockup.

### A1 / A2 — Welcome & consent

```
┌────────────────────────────────────────────────────────────────────┐
│ [logo] Ferncove Recorder                                  ─  □  ✕  │ 34px title bar
├──────────────────────────────────┬─────────────────────────────────┤
│ [logo] Ferncove Recorder         │ Set up in one step              │
│ Play normally.                   │ What should we call you?        │
│ Help a small AI learn.           │ [ Display name        / Mira ]  │
│ Lead paragraph (3 lines)         │ Used only in this app to greet  │
│ [icon] What's recorded           │ ☐ I understand what's recorded, │
│        one-line explainer        │   and I agree to the plain-     │
│ [icon] What's never recorded     │   language agreement.           │
│        one-line explainer        │ [ Agree & continue ]  (block)   │
│ [icon] Where it goes             │ No account, password, or email. │
│        one-line explainer        │ You can change your mind any…   │
│  (block meadow, bottom-right)    │                                 │
└──────────────────────────────────┴─────────────────────────────────┘
```

### B1 — Home, first time (empty)

```
┌────────────────────────────────────────────────────────────────────┐
│ [logo] Ferncove Recorder │ Home  Contributions  Settings │  (M) Mira │ app bar 52px
├────────────────────────────────────────────────────────────────────┤
│ Welcome, Mira                                                      │
│ Ready to play?                                                     │
│ ┌───────────────────────────────────────────────┬───────────────┐  │
│ │ Start a new world                             │ block+sprout  │  │
│ │ The game opens in its own window. Play…       │ illustration  │  │
│ │ [▶ Play a new world]                          │               │  │
│ └───────────────────────────────────────────────┴───────────────┘  │
│ Recent contributions                                               │
│ ┌───────────────────────────────────────────────────────────────┐  │
│ │                [tray icon]  No sessions yet                   │  │
│ │     When you finish playing, your session shows up here.      │  │
│ └───────────────────────────────────────────────────────────────┘  │
│         [lock] Saved on this PC first. Nothing is shared…          │
└────────────────────────────────────────────────────────────────────┘
```

### B2 — Home, returning (with offline banner)

```
┌────────────────────────────────────────────────────────────────────┐
│ [logo] Ferncove Recorder │ Home  Contributions  Settings │  (M) Mira │
├────────────────────────────────────────────────────────────────────┤
│ (i) You're offline. You can still play and save sessions…          │
│ Ready to play?   Welcome back, Mira                                │
│ ┌──────────────────────────────┐ ┌───────────────────────────────┐ │
│ │ [thumb] Continue your world  │ │ [+]  Start a new world        │ │
│ │         Wren's Meadow · …    │ │      A fresh world. Wren's…   │ │
│ │ [→ Continue playing]         │ │ [New world]                   │ │
│ └──────────────────────────────┘ └───────────────────────────────┘ │
│ Recent contributions                                      See all  │
│ ┌───────────────────────────────────────────────────────────────┐  │
│ │ Today, 4:12 PM      Wren's Meadow · 22 min · 318 MB  [On this PC] [Share]   │
│ │ Yesterday, 8:05 PM  Wren's Meadow · 41 min · 640 MB  [✓ Shared]   [Receipt] │
│ │ Sat, Dec 12         Wren's Meadow · 6 min · 84 MB    [! Has a note][Review] │
│ └───────────────────────────────────────────────────────────────┘  │
│         [lock] Saved on this PC first. Nothing is shared…          │
└────────────────────────────────────────────────────────────────────┘
```

### B3 — Your sessions (Contributions)

```
┌────────────────────────────────────────────────────────────────────┐
│ app bar (Contributions active)                                     │
├────────────────────────────────────────────────────────────────────┤
│ Your sessions                                                      │
│ Everything you've recorded, kept on this PC until you delete it.   │
│ [ All 5 ] On this PC 1  Shared 2  Has a note 1  Couldn't use 1     │
│ ┌───────────────────────────────────────────────────────────────┐  │
│ │ Today, 4:12 PM       Wren's Meadow · 22 min · 318 MB          │  │
│ │                      [On this PC] [Share] [Export] [Delete]    │  │
│ │ … 4 more rows: Shared ×2 (Receipt/Export/Delete),              │  │
│ │   Has a note (Review/Export/Delete), Couldn't use (Check again/Delete) │
│ └───────────────────────────────────────────────────────────────┘  │
│ 5 sessions · 1.4 GB on this PC         [Open sessions folder]      │
└────────────────────────────────────────────────────────────────────┘
```

### C1 — Recording companion over the game

```
┌────────────────────────────────────────────────────────────────────┐
│  ┌──────────────────────────────────────────┐   ┌────────────────┐ │
│  │ Luanti — Wren's Meadow            ─ □ ✕  │   │ [logo] Ferncove │ │
│  ├──────────────────────────────────────────┤   │      Collector │ │
│  │                                          │   ├────────────────┤ │
│  │   original block-meadow illustration     │   │ ● Recording  [Wren's Meadow] │
│  │   (sky, stepped hills, trees, pond,      │   │ Saved on this PC as you play. │
│  │    generic hotbar — no game assets)      │   │ [ Stop & Save ] [ Hide ]      │
│  │                                          │   │ Play however you want.        │
│  │                                          │   │ No goals, no timer.           │
│  └──────────────────────────────────────────┘   └────────────────┘ │
│         game runs in its own normal window; companion floats above  │
└────────────────────────────────────────────────────────────────────┘
```

Companion is 346 px wide, always-on-top, draggable, non-focus-stealing while the game has focus; positioned top-right of the work area with a 12 px screen margin.

### D0 — Finishing your session

```
┌────────────────────────────────────────────────────────────────────┐
│ app bar: [logo] Ferncove Recorder                         (M) Mira │
├────────────────────────────────────────────────────────────────────┤
│                  Finishing your session                            │
│     This usually takes a few seconds. Keep this window open,       │
│     or close it — we'll pick up where we left off.                 │
│        ┌──────────────────────────────────────────────┐            │
│        │ (✓) World saved and closed                   │            │
│        │     Wren's Meadow is safe for next time.     │            │
│        │ (✓) Recording file finished                  │            │
│        │     318 MB saved to this PC.                 │            │
│        │ (◌) Checking your recording           64%    │            │
│        │     Making sure it has everything…           │            │
│        │     ▓▓▓▓▓▓▓▓▓▓▓▓▓▓░░░░░░░░                   │            │
│        └──────────────────────────────────────────────┘            │
│     (i) You can close this window. If you do, finishing            │
│         continues the next time you open Ferncove Recorder.        │
└────────────────────────────────────────────────────────────────────┘
```

### D1 / D2 / D3 — Validation result (shared layout)

```
┌────────────────────────────────────────────────────────────────────┐
│ app bar: [logo] Ferncove Recorder                         (M) Mira │
├────────────────────────────────────────────────────────────────────┤
│                          ( ✓ / ! / ✕ )  56px tinted badge          │
│              Saved and ready to share.   (22px, centred)           │
│      One-sentence explanation, max 622px, centred                  │
│        ┌──────────────────────────────────────────────┐            │
│        │ (✓) Game views             Clear and complete│            │
│        │ (✓) Controls & movement    Recorded          │            │
│        │ (✓) World details          Recorded          │            │
│        └──────────────────────────────────────────────┘            │
│        [folder] Saved on this PC · Sessions › Today, 4:12 PM · 318 MB │
│                                              Open folder (right)   │
│              [ Share this session ]  [ Export a bundle ]  Done — keep │
│         Nothing has been uploaded. Sharing is always your choice.  │
└────────────────────────────────────────────────────────────────────┘
         D2: amber badge, one warning row, same actions.
         D3: brick badge, failed row, [Done] [Try checking again] [Delete…].
```

### E1–E4 — Share this session

```
┌────────────────────────────────────────────────────────────────────┐
│ app bar: [logo] Ferncove Recorder                         (M) Mira │
├────────────────────────────────────────────────────────────────────┤
│ ← Today, 4:12 PM                                                   │
│ Share this session [Offline chip in E4]                            │
│ One-line lead: You choose what happens next…                       │
│ ┌───────────────────────────────────────┐  ┌─────────────────────┐ │
│ │ [thumb] Today, 4:12 PM                │  │ [↥] Send to the     │ │
│ │ Wren's Meadow · 22 min · 318 MB       │  │     Ferncove project │ │
│ │ ✓ Checked — looks good                │  │ body copy           │ │
│ ├───────────────────────────────────────┤  │ [ Upload session ]  │ │
│ │ What gets sent                        │  │ tiny IP-address note│ │
│ │ ✓ The recording — how you played,     │  ├─────────────────────┤ │
│ │   and a coarse view of nearby blocks  │  │ [↗] Export a bundle │ │
│ │ ✓ Session details — date, length,     │  │     (.zip)          │ │
│ │   check result                        │  │ body copy           │ │
│ │ ✓ A random contributor code — not     │  │ [ Export a bundle… ]│ │
│ │   your name or account                │  │                     │ │
│ │ ─────────────────────────────────────  │  │                     │ │
│ │ [lock] Display name stays in this app │  │                     │ │
│ └───────────────────────────────────────┘  └─────────────────────┘ │
│ [trash] Delete from this PC…                                       │
└────────────────────────────────────────────────────────────────────┘
   E2: upload card → "Uploading… 46%" bar, "148 MB of 318 MB · About 2 minutes left",
       Cancel upload.  E3: "Uploaded — thank you!", receipt MC-7K4P-2QX9, Done.
   E4: chip "Offline", card "You're offline" + Try again; Export "Works offline."
   Export card in every frame: "Export a bundle (.zip)" — "Create a zip bundle on
   this PC… Nothing is sent anywhere." — [Export a bundle…]
   Current v1 (export-only) build: Export is the primary action; the Upload card and
   E2–E4 are absent until an upload service exists (E0 consent below).
```

### E0 / E0-done — Export bundle consent (current v1 path)

```
┌────────────────────────────────────────────────────────────────────┐
│ Export this session?                                          [X]  │
│ Creates one .zip bundle on this PC. Nothing is sent anywhere.      │
│ You're about to make a Ferncove data bundle from "Today, 4:12 PM".  │
│ If you give this file to the Ferncove project, its maintainers and  │
│ approved researchers may keep, study, copy, and process it…        │
│ ┌────────────────────────────────────────────────────────────────┐ │
│ │ Inside: how you played (20 times a second), coarse nearby-     │ │
│ │ block views (not screenshots), session details, a random       │ │
│ │ contributor code. Not inside: display name, chat, logs, world  │ │
│ │ save.                                                          │ │
│ └────────────────────────────────────────────────────────────────┘ │
│ ☐ I understand what's in this bundle and agree to the Ferncove      │
│   Data Grant (v1.0). I choose each export myself.                  │
│ Esc cancels                             [ Cancel ] [ Export bundle… ]│
└────────────────────────────────────────────────────────────────────┘
  E0-done: "Bundle saved" · ferncove-20261214-7k4p2qx9.zip · 318 MB ·
           BUNDLE ID b_7k4p2qx9 · "It's on this PC, in your Exports folder.
           Give it to the Ferncove project only if you want to — nothing
           has been sent." · [Open folder] [Done]
```

### F1 — Settings · F2 — About & privacy

```
F1                                       F2
┌──────────────────────────────────────┐ ┌──────────────────────────────────────┐
│ app bar (Settings active)            │ │ app bar (Settings active)            │
│ Settings            About & privacy →│ │ ← Settings                           │
│ Simple on purpose. There isn't much… │ │ [logo] Ferncove Recorder             │
│ ┌──────────────────────────────────┐ │ │ Version 1.0.0 · Windows 10 and 11…   │
│ │ Display name        [Mira] [Save]│ │ │ One paragraph: what the app is.      │
│ └──────────────────────────────────┘ │ │ [shield] Recordings stay on this PC… │
│ ┌──────────────────────────────────┐ │ │ ┌──────────────────────────────────┐ │
│ │ Save location   [Open] [Change…] │ │ │ │ How your data is used      [Open]│ │
│ │ Storage         [Manage sessions]│ │ │ │ Third-party notices        [View]│ │
│ └──────────────────────────────────┘ │ │ │ Updates                   [Check]│ │
│ ┌──────────────────────────────────┐ │ │ │ Project website            [Open]│ │
│ │ [lock] Sessions are never uploaded│ │ │ └──────────────────────────────────┘ │
│ │       unless you click Upload…   │ │ │ Independent open-source projects…    │
│ │ Plain-language agreement  [Read] │ │ │ No telemetry. No analytics.          │
│ │ Shared sessions         [Remove…]│ │ └──────────────────────────────────────┘
│ └──────────────────────────────────┘ │
└──────────────────────────────────────┘
```

---

## 6. Microcopy library (exact strings)

All strings below are the exact copy used in `mockup.html`. Place names (`Mira`, `Wren's Meadow`, `Today, 4:12 PM`, `MC-7K4P-2QX9`, `318 MB`, `46 %`) are sample data.

### 6.1 Welcome & consent

| Element | Copy |
|---|---|
| Brand | Ferncove Recorder |
| Headline | Play normally. Help a small AI learn. |
| Lead | Ferncove Recorder saves recordings of your game sessions so a small AI can learn to play like a person. Sharing is always your choice. |
| Fact 1 | **What's recorded** — How you move, look, and play, plus a coarse view of nearby blocks. Not screenshots or video. |
| Fact 2 | **What's never recorded** — Your screen, microphone, camera, chat messages, or anything outside the game. |
| Fact 3 | **Where it goes** — Saved on this PC first. Uploaded only if you choose. |
| Form title | Set up in one step |
| Name label / placeholder | What should we call you? / Display name |
| Name helper | Used only in this app to greet you. A first name or nickname is fine. |
| Consent | I understand what's recorded, and I agree to the plain-language agreement. *(the last five words are the link)* |
| Primary (disabled → enabled) | Agree & continue |
| Footer | No account, password, or email. You can change your mind anytime. |

**Agreement dialog — "The plain-language agreement"** (subtitle: *Version 1.0 · December 2026 · No lawyers were involved.*)

1. **What this app is** — Ferncove Recorder is a small desktop app from the Ferncove project. It records your play sessions in Luanti (with the Mineclonia game) so a small AI can learn to play.
2. **What gets recorded** — How you move, look, and use controls; a coarse, low-resolution view of nearby blocks and creatures (not screenshots or video); and basic details about the session and world. Recording starts when you start a world and stops when you click Stop & Save.
3. **What never gets recorded** — Your screen, microphone, camera, chat messages, other apps, or anything you type outside the game. There are no accounts, passwords, or email addresses.
4. **Where it's kept** — On this PC. A session only reaches the Ferncove project when you choose Share and click Upload session, or export a bundle and give it to the project yourself.
5. **Your choices** — You can export a bundle, delete any session, or stop using the app at any time. A file you give away is out of the app's hands. After an upload, you get a receipt code you can use to ask for it to be removed.
6. **What shared sessions are used for** — They may be used to train and study AI models that play games. They are not sold.
7. **Under 16?** — Ask a parent or guardian before sharing a session.

Footer: *That's the whole agreement. It describes what the app actually does, in the order you'll meet it.* Actions: *Close* · hint *Esc closes*.

### 6.2 Home

| Element | Copy |
|---|---|
| Greeting (empty / returning) | Welcome, Mira / Welcome back, Mira |
| H1 | Ready to play? |
| Hero H2 | Start a new world |
| Hero body | The game opens in its own window. Play however you want — explore, build, wander. When you're done, click Stop & Save in the Ferncove Recorder window. |
| Hero button | Play a new world |
| Returning cards | **Continue your world** — Wren's Meadow · Last played yesterday → *Continue playing*; **Start a new world** — A fresh world. Wren's Meadow stays as it is. → *New world* |
| Section title / link | Recent contributions / See all |
| Empty title / text | No sessions yet / When you finish playing, your session shows up here. You can choose to share it then. |
| Trust line | Saved on this PC first. Nothing is shared unless you choose. |
| Offline banner | You're offline. You can still play and save sessions. Sharing will wait until you're back online. |
| Warning banner | A few seconds of game views were skipped when the game paused. The rest of the session is complete. |
| Error banner | We couldn't open the game. Your saved world and sessions are safe. — *Try again* |

Row summaries: `Wren's Meadow · 22 min · 318 MB`; chips: `On this PC`, `Shared`, `Has a note`, `Couldn't use`; row buttons: `Share`, `Receipt`, `Review`.

### 6.3 Your sessions (Contributions)

| Element | Copy |
|---|---|
| H1 / sub | Your sessions / Everything you've recorded, kept on this PC until you delete it. |
| Filters | All 5 · On this PC 1 · Shared 2 · Has a note 1 · Couldn't use 1 |
| Row actions | `Share` / `Receipt` / `Review` / `Check again`; `Export`; `Delete` |
| Footer | 5 sessions · 1.4 GB on this PC · Deleting frees space here. Shared copies stay until removed with a receipt. · *Open sessions folder* |

**Delete dialog (not shared):** *Delete this session?* — subtitle *Not shared · stored only on this PC* — "This removes “Today, 4:12 PM” from this PC. It hasn't been shared, so it can't be recovered." — *Keep it* (initial focus) / *Delete from this PC* — hint *Esc keeps it*.

**Delete dialog (shared):** subtitle *Shared · receipt MC-7K4P-2QX9* — "This removes “Today, 2:30 PM” from this PC. The copy you shared stays in the Ferncove project." — inset: "To remove the shared copy too, use receipt MC-7K4P-2QX9 under Settings → Remove a shared session."

### 6.4 Recording companion

| State | Copy |
|---|---|
| Recording | **Recording** · chip `Wren's Meadow` · Saved on this PC as you play. · **[Stop & Save]** [Hide] · *Play however you want. No goals, no timer.* |
| Opening | **Opening your world…** · The game window will appear in a moment. · [Cancel] |
| Game closed | **The game closed.** · Your play so far is saved on this PC. · [Finish & check] [Open game again] |
| Saving | **Saving your session…** · Closing Wren's Meadow and finishing the recording. · [Saving…] (disabled) |
| Hidden (tray notification) | Ferncove Recorder · still running — **Still recording Wren's Meadow** — Click the leaf icon in the system tray to bring this window back. |
| Tray menu | Open Ferncove Recorder · Stop & Save… · Quit (opens the Stop & Save confirmation while recording) |

**Stop & Save confirmation**

- Title: **Stop and save this session?**
- Body: We'll close your world, finish the recording, and check it. Your session is saved on this PC — nothing is uploaded.
- Inset: **Wren's Meadow** stays saved. You can continue it next time.
- Hint: *Esc keeps playing*
- Buttons: [Keep playing] [Stop & Save]

### 6.5 Stop & Save progress

| Element | Copy |
|---|---|
| H1 | Finishing your session |
| Lead | This usually takes a few seconds. Keep this window open, or close it — we'll pick up where we left off. |
| Step 1 (done) | **World saved and closed** — Wren's Meadow is safe for next time. |
| Step 2 (done) | **Recording file finished** — 318 MB saved to this PC. |
| Step 3 (running) | **Checking your recording** — Making sure it has everything the project needs. · `64%` |
| Note | You can close this window. If you do, finishing continues the next time you open Ferncove Recorder. |
| Save error | **We couldn't finish saving** — Something interrupted the save, but your recording is still on this PC. Nothing is lost. — **What happened:** the sessions folder was busy or unavailable. — [Try again] [Open session folder] |

### 6.6 Validation results

| | Good (D1) | Has a note (D2) | Couldn't use (D3) |
|---|---|---|---|
| Headline | Saved and ready to share. | Saved — with one note. | We couldn't use this recording. |
| Explanation | Your session is safe on this PC. We checked the recording, and it has everything the project needs. | The game paused for a moment, so a few seconds of views are missing. Everything else is complete, and this session is still useful. | The game closed before the recording could finish, so this session is incomplete. Your world is safe, and nothing was uploaded. |
| Game views | Clear and complete | A few views were skipped when the game paused | Ended early when the game closed |
| Controls & movement | Recorded | Recorded | Recorded up to the end |
| World details | Recorded | Recorded | Saved — Wren's Meadow is safe |
| Saved strip | **Saved on this PC** · Sessions › Today, 4:12 PM · 318 MB · *Open folder* | **Saved on this PC** · Sessions › Sat, Dec 12 · 84 MB · *Open folder* | **Unfinished recording kept on this PC** · Sessions › Fri, Dec 11 · 31 MB · *Open folder* |
| Actions | [Share this session] [Export a bundle] *Done — keep it on this PC* | Same as Good | [Done] [Try checking again] *Delete this session…* |
| Footer | Nothing has been uploaded. Sharing is always your choice. | The note travels with the session so the project knows what to expect. Nothing has been uploaded yet. | Nothing was uploaded. You can keep this session on this PC, or delete it to free up space. |

**Export-only v1 build:** there is no upload yet, so D1/D2's footer becomes *"Nothing has left this PC. Exporting is always your choice."* (same slot and length) and the primary button is *Export a bundle*. The "Has a note" flag still travels with the bundle, because the sanitized validation report inside it carries the quality flag and warnings.

Optional collapsed disclosure (not in the 900 × 600 frame; available under the check card in production): **Details for the curious** — file count, total size, recording length, check results, and a *Copy details* button. Never required, never shown by default.

### 6.7 Share, export, upload

| Element | Copy |
|---|---|
| Back link | ← Today, 4:12 PM |
| H1 / lead | Share this session / You choose what happens next. Uploading sends a copy to the Ferncove project; this session stays on this PC either way. |
| Session card | **Today, 4:12 PM** · Wren's Meadow · 22 min · 318 MB · ✓ Checked — looks good |
| What gets sent | **The recording** — how you played and a coarse view of nearby blocks · **Session details** — date, length, and check result · **A random contributor code** — not your name or account · *Your display name stays in this app. No account, email, chat, microphone, or camera data.* |
| Delete link | Delete from this PC… |
| Upload card (ready) | **Send to the Ferncove project** — Uses a normal internet connection. You can cancel anytime — your copy on this PC stays. — [Upload session] — *The server sees your IP address when you connect, as with any website.* |
| Export card | **Export a bundle (.zip)** — Create a zip bundle on this PC to back it up or give to the Ferncove project. Nothing is sent anywhere. — [Export a bundle…] — *Works offline.* |
| Uploading (E2) | **Uploading… 46%** · `148 MB of 318 MB` · `About 2 minutes left` · Keep using the app if you like. If you close it, the upload pauses and resumes later. — [Cancel upload] — *Your copy on this PC stays safe.* · Session line: *Uploading — you can leave this screen* |
| Uploaded (E3) | **Uploaded — thank you!** — Your session is now part of the Ferncove project. Thank you for helping a small AI learn. — `RECEIPT MC-7K4P-2QX9` — Keep this code to remove it later: *Ask to remove this session* — [Done] · Session line: *Shared — thank you* |
| Offline (E4) | H1 chip: `Offline` · Lead: You're offline. You can still export this session; sharing will work when you're back online. · Upload card: **You're offline** — Connect to the internet to share this session. Nothing is lost — it stays on this PC until you upload or delete it. — [Try again] — *We'll check your connection when you click.* · Export card note: *Works offline.* |
| Paused upload (not framed; same card as E2) | **Upload paused** — You closed the app before this finished. It will continue from where it stopped. — [Resume upload] [Cancel upload] |
| Upload failed (not framed) | **The upload didn't finish** — Your session is still safe on this PC. Nothing was shared yet. — [Try again] [Export a bundle…] |

**Export bundle consent — E0 / E0-done (current v1 path):**

| Element | Copy |
|---|---|
| Title / subtitle | **Export this session?** / Creates one .zip bundle on this PC. Nothing is sent anywhere. |
| Body | You're about to make a **Ferncove data bundle** from “Today, 4:12 PM”. If you give this file to the Ferncove project, its maintainers and approved researchers may keep, study, copy, and process it to research, train, test, and improve Ferncove agents and world models. You keep ownership of your data. The project won't sell it or publish your raw session. |
| Inside / not inside | **Inside:** how you played (20 times a second), coarse nearby-block views (not screenshots), session details, and a random contributor code. **Not inside:** your display name, chat, logs, or the world save. |
| Consent (unticked) | I understand what's in this bundle and agree to the **Ferncove Data Grant (v1.0)**. I choose each export myself. |
| Actions | *Esc cancels* · [Cancel] · [Export bundle…] (disabled until the box is ticked) |
| Saved (E0-done) | **Bundle saved** — `ferncove-20261214-7k4p2qx9.zip · 318 MB` — `BUNDLE ID b_7k4p2qx9` — It's on this PC, in your Exports folder. Give it to the Ferncove project only if you want to — nothing has been sent. — [Open folder] [Done] |

**Status labels used everywhere:** `On this PC` (neutral) · `Shared` (green, check) · `Has a note` (amber, info) · `Couldn't use` (brick, x) · `Offline` (slate, cloud-off) · `Recording` (terracotta, dot) · `Uploading` / `Upload paused` (slate, spinner / pause).

### 6.8 Settings & About

| Element | Copy |
|---|---|
| H1 / sub | Settings / Simple on purpose. There isn't much to set up. · link *About & privacy →* |
| Display name | label **Display name** · helper Used only in this app to greet you. Not included in bundles or uploads. · [Mira] [Save] · inline saved state: *Saved* (fades to check) |
| Save location | label **Save location** · helper `Local app data › Ferncove\Recorder` · [Open folder] [Change…] |
| Storage | label **Storage** · helper 1.4 GB used by 5 sessions. Deleting a session frees its space right away. · [Manage sessions] |
| Statement | Sessions are never uploaded unless you click Upload session. |
| Agreement row | **Plain-language agreement** — The short version you agreed to when you started. — [Read] |
| Shared sessions row | **Shared sessions** — Remove a session you shared from the project using its receipt code. — [Remove…] |
| About title | **Ferncove Recorder** — Version 1.0.0 · Windows 10 and 11 · December 2026 |
| About paragraph | A small desktop app from the Ferncove project. It records human play sessions in Luanti with the Mineclonia game so a small AI can learn to play. Free, with no accounts, ads, or tracking. |
| About trust callout | Recordings stay on this PC until you choose to share them. You can export or delete them at any time. |
| About rows | **How your data is used** — A plain-language page about what happens to shared sessions. [Open] · **Third-party notices** — Luanti, Mineclonia, and other open-source pieces. [View] · **Updates** — You're up to date. Updates are never installed without asking. [Check now] · **Project website** — Read about Ferncove and its research. [Open] |
| About footer | Luanti and Mineclonia are independent open-source projects and are not affiliated with this app or with Mojang or Microsoft. No telemetry. No analytics. No account. |

**Export-only v1 build:** the statement strip reads *"Sessions never leave this PC unless you export a bundle. Exports are always your choice."*; the *Shared sessions* row is absent until upload exists; the *Plain-language agreement* dialog carries the same summary plus the Ferncove Data Grant v1.0 text used at export time.

**Remove a shared session / account-less removal flow (Settings → Remove… — upload-enabled variant only):**
1. *Remove a shared session* — "Enter the receipt code you got when you uploaded, or pick a shared session below."
2. List of shared sessions with receipts: `Today, 2:30 PM · MC-7K4P-2QX9`; or a receipt input.
3. *Request removal* — "We'll send a removal request for this receipt. After you confirm, the session is hidden from the project within 30 days and deleted within 90 days." (final retention numbers live in the published privacy page; the UI must state the real numbers once agreed).
4. Confirmation: "Removal requested for MC-7K4P-2QX9. It stays on this PC until you delete it."

---

## 7. Interaction rules

### 7.1 Starting a session

- Home → *Play a new world* or *Continue playing*: the app first shows the companion in its **Opening your world…** state (with Cancel) while it launches Luanti in a separate normal window with the recording mod.
- Recording begins automatically **when the world actually loads** (not when the button is clicked). From that moment the companion shows **Recording** and the app's close button hides to tray.
- If the game fails to launch: banner *"We couldn't open the game. Your saved world and sessions are safe."* with *Try again*. No recording is created.
- World persistence mirrors Luanti: continuing reopens Wren's Meadow with the same inventory, position, and world changes. A new world is a fresh world; the previous one stays saved.

### 7.2 Closing during a recording (the full matrix)

| User action | What happens |
|---|---|
| Clicks **X** on the companion | Companion hides to the system tray; recording **continues**; the first time, a Windows notification says *"Still recording Wren's Meadow — click the leaf icon in the system tray to bring this window back."* The tray icon stays visible and its tooltip reads `Ferncove Recorder — recording`. |
| Clicks **Hide** on the companion | Same as companion X. The game keeps running and focus is never stolen. |
| Tray → **Open Ferncove Recorder** (or double-click tray icon) | Companion reappears at the same screen position. |
| Closes the game window itself (X, Alt+F4, crash) | Companion switches to *"The game closed. Your play so far is saved on this PC."* with **[Finish & check]** (initial focus) and *Open game again*. Finish & check runs the normal finalize + validation path on what was recorded. Nothing is discarded automatically. |
| **Quit from tray** or taskbar close while recording | Opens the Stop & Save confirmation (*Keep playing* initial focus). Choosing *Stop & Save* runs the normal save + validate flow. There is no "quit and lose recording" option anywhere. |
| Windows sign-out / shutdown | App attempts world-save + finalize within the OS shutdown window; if interrupted, next launch detects the unfinished session and offers **Finish saving last session**. |
| App crash or power loss | Recording shards already written remain on disk. Next launch shows a single recovery card before Home: *"We found a session that didn't finish saving."* — *Finish saving* (primary) / *Keep for later*. Recovery repairs any partial final record and runs validation; a recovered session that still can't pass is listed as **Couldn't use**, never silently deleted. |
| Closes the main window during saving/checking | Safe. The finalize queue is persisted; before Home renders on next launch the app shows *"Finishing your last session…"* and continues. |

### 7.3 "Stop & Save" — confirmation and sequence

1. Companion **Stop & Save** or tray **Stop & Save…** opens the confirmation dialog (C2). Initial focus is **Keep playing** when opened from the companion button; **Stop & Save** when opened from tray Quit or the window close button. `Esc`, `X`, or clicking outside = Keep playing. Focus returns to where it was.
2. On confirm: the companion immediately switches to **Saving your session…** with a disabled button; the main Ferncove Recorder window comes to the front on the D0 progress screen. The game is asked to save the world first, then to close cleanly.
3. Fixed order, reflected in the three steps: **World saved and closed** → **Recording file finished** → **Checking your recording**. A step only appears as done when the operation actually completes; the bar tracks files checked ÷ total files.
4. Saving runs as a resumable local job. Closing the window does not cancel it. There is no Cancel button on finalize (cancelling would only risk a half-written session); the user can simply close the window.
5. On a recoverable I/O error, D0-err appears: *Try again* / *Open session folder*. The recording is never deleted by the error path.
6. When validation ends, the same window transitions (200 ms fade, no reload) to D1, D2, or D3.

### 7.4 How the user knows data is safe locally

- **Constant trust line** on Home: *"Saved on this PC first. Nothing is shared unless you choose."*
- **Companion reassurance** while playing: *"Saved on this PC as you play."* A tiny check in the companion flickers softly after each real write flush (no clocks, no "last saved 3 s ago" timer).
- **Result strip** names the location in human terms (`Sessions › Today, 4:12 PM`) with *Open folder*, and Settings shows `Local app data › Ferncove\Recorder` plus storage used.
- **Nothing is ever removed as a side effect** of validation, export, upload, or an error. Deletion only happens from an explicit delete action with a confirmation whose default is *Keep it*.
- **No auto-upload or auto-export path exists.** Saving, closing, updating, and crashing never send or export anything. A bundle `.zip` is only created after the E0 checkbox is ticked and *Export bundle…* is clicked. When upload exists, the only upload trigger is the *Upload session* button on E1.
- **Display name stays local.** It is used for the greeting and user chip only; the recorder and exporter never include it in recordings, bundles, or uploads.

### 7.5 Validation thresholds (mapping to the real recorder)

The product copy hides the technical criteria behind three human rows, but the checks themselves stay real. Mapping to the v1 crate comes from `src/validate.rs` (`Report`) and `src/session.rs`; exact quality thresholds remain the validator's call:

| Row in UI | Underlying check (internal only) |
|---|---|
| Game views | `views` (48 × 27 semantic depth frames at 5 Hz), `cubes` (16 × 16 × 16 block samples), and `view_state_pct` (view/block-state pairs): coverage and consistency. Gaps during a pause become a **note**; a stream that ends early becomes **couldn't use**. |
| Controls & movement | Gameplay rows at 20 Hz are present and span the recording, with real activity (`moving_rows`, `looking_rows`, `jump_rows`, `dig_rows`, `place_rows`, `slot_rows`) and no dropped rows or write errors. |
| World details | State rows are present and complete (`state_errors = 0`), the world save succeeded, and the validator's `usable()` gate holds (`passed`, no errors, `rows > 0`, `ticks > 0`). |

Outcome mapping: a usable take with warnings → **Has a note**; a usable take with no warnings → **Good**; a take failing `usable()` → **Couldn't use** (the local state becomes `review`). The take's `quality` flag (`good` / `bad`), `stop_reason` (for example `crash_recovered`), and warnings travel into the bundle's sanitized validation report. Do not invent pass/fail criteria beyond the validator — never claim "ready to share" if the validator would reject the session. Keep *eye*, *frames*, and *pictures* out of on-screen copy; the user-facing label is **Game views**.

### 7.6 Export

- **Export a bundle…** is the current v1 way a copy leaves the app. It first opens **E0** — the Ferncove Data Grant explained in plain words, with its own unticked consent checkbox; *Export bundle…* stays disabled until the box is ticked, and creating a bundle is always a separate click. *Cancel*, `Esc`, `X`, or clicking outside closes with nothing created.
- On confirm the app builds a `.zip` bundle in a temp folder and moves it to the chosen path (default under `Documents\Ferncove Contributions\`, named `ferncove-<date>-<id>.zip`). Contents: gameplay rows with the player name field stripped, coarse block/view data, a sanitized validation report, a short `README.txt`, `LICENSE.txt` (the Ferncove Data Grant), and `THIRD-PARTY.txt`. The bundle contains **no** world save, logs, chat, free-text notes, player alias, or display name (`display_name_included: false`).
- Export **copies**; it never moves or deletes the session. The original stays listed with its status unchanged. The local session record keeps the export time, path, bundle ID, and Data Grant version + text hash.
- Progress uses N/M bytes; errors keep the partial export (or clean the temp file) and say plainly: *"We couldn't finish exporting. Your session is still safe on this PC."* with *Try again* / *Choose another folder*.
- Success shows **E0-done**: *"Bundle saved"*, file name and size, the bundle ID, and *"Give it to the Ferncove project only if you want to — nothing has been sent."* with *Open folder* and *Done*. Export works fully offline.
- If an upload service exists later, the Export card stays exactly as on E1; the consent step and the bundle contents do not change.

### 7.7 Upload (upload-enabled variant)

> The current v1 backend has no upload endpoint and ships export-only. Keep the Upload card, E2, E3, E4, and the receipt/removal flows hidden behind a server capability flag until an endpoint exists. Nothing below should be simulated client-side.

1. **Trigger:** only the *Upload session* button on E1 (or *Resume upload* after a pause). No upload starts from any other screen or automation.
2. **What is sent:** exactly the three lines on E1 (recording, session details, random contributor code) plus transport metadata. The display name is never included. The IP-address note is visible before the click.
3. **Progress:** bytes sent ÷ total bytes; ETA derived from the transfer rate over the trailing 15 seconds, rounded to "About 1 minute left / About 2 minutes left"; if the rate is unknown or noisy, show *"Checking your connection…"* and the byte counters only.
4. **Cancel upload:** always visible during upload. Immediately aborts the request, asks the server to drop partial chunks (or they auto-expire in ≤ 24 h), and returns the card to the ready state with a neutral line: *"Upload cancelled. Your session is still on this PC."* No guilt copy.
5. **Cancel confirmation:** none needed — cancelling has no destructive local effect.
6. **Closing the app mid-upload:** pauses; the session row shows `Upload paused`; E1 shows *Resume upload* and re-sends only missing chunks. Leaving the Share screen while the app stays open lets the upload continue; a slim progress pill appears next to the session row so navigation never silently kills it.
7. **Network loss mid-upload:** pauses with *"Your connection dropped. We'll continue when you're back online — or click Resume."* Retries with capped exponential backoff while the app is open; never blocks any other action.
8. **Success:** E3 with receipt code; the code is stored with the local session and viewable forever from Contributions → Receipt. *Done* returns to Home, where the row shows `Shared`.
9. **Removal:** *Ask to remove this session* or Settings → *Remove…* (receipt flow in §6.8). Uploaded copies persist server-side under the retention stated on the published privacy page; the UI must state real numbers before release.

### 7.8 Delete

- **Entry points:** Contributions row *Delete*, D3 *Delete this session…*, Share's *Delete from this PC…*.
- **Dialog:** B4. Default focus *Keep it*; Esc keeps; destructive button is brick-filled, never the default.
- **Local-only session:** deleted from the local folder and list; copy states the irreversibility once, without shaming.
- **Shared session:** deletes local files; explicitly states the shared copy stays and points to the receipt flow. If currently offline, the statement remains true; no removal request is queued silently.
- **Large sessions:** delete frees space immediately; a *Deleting…* inline state disables that row's actions rather than showing a fake progress bar.
- **No "Delete all"** button in v1 (too easy to misfire); Settings → Manage sessions jumps to the filtered list where each deletion is individual.

### 7.9 Display name & settings

- Display name: 1–24 characters after trimming, any script, stored only in the local profile (`%LOCALAPPDATA%\Ferncove\Recorder`). It is used for the greeting and user chip and is **never** written into recordings, export bundles, or uploads (`display_name_included: false` in the v1 exporter). No server-side moderation is needed; if a future version ever wanted to include it, that would require a new explicit consent, never a silent change.
- Changing the display name only changes local UI text; it has no effect on existing sessions, bundles, or uploads.
- Save location change moves existing sessions only after an explicit choice: *"Move 5 existing sessions to the new folder?"* (default: keep them where they are, update path for new sessions).
- "Start over / Reset app" lives at the bottom of About & privacy behind a confirm: it clears local settings and consent but **does not delete sessions** unless the user separately chooses delete.

---

## 8. State coverage matrix

| State | Where it appears in the mockup |
|---|---|
| Empty | `#b1` Home first run (no world, no sessions); filter counts zero states; receipt input empty |
| Recording | `#c1` companion over game; component board `Recording` chip |
| Saving / finalizing | `#d0` Finishing your session; `#c-states` Saving your session…; `#a3` none |
| Success | `#d1` Saved and ready to share; `#e0-done` Bundle saved; `#e3` Uploaded — thank you! (upload variant); board `Looks good` swatch |
| Warning / has a note | `#d2` Saved — with one note; `#b2` row `Has a note`; banner strip warning |
| Error / failure | `#d3` We couldn't use this recording; `#d0-fail` We couldn't finish saving; banner strip error; `#c-states` The game closed |
| Offline | `#b2` Home with offline banner; `#e4` Share offline with `Try again` + working Export; board `Offline` chip |
| Partial / edge | `#c-states` Opening your world…, Hidden to tray notification; B4 delete (local-only vs shared); `#e0` export consent with unticked box and disabled button; board disabled button, checkbox off/on |

---

## 9. What to avoid

**Dark patterns — never ship these**

- Pre-checked consent, "By continuing you agree to upload…", or bundling upload with Stop & Save; likewise a pre-ticked Data Grant checkbox or an export button that works before consent.
- Auto-upload, upload-on-charge, or a vague "Help improve Ferncove" toggle that hides data sending. There is no upload toggle at all; every upload is a per-session click.
- Guilt or loss framing: *"Are you sure? You'll lose your contribution!"*, *"Most players record at least 30 minutes"*, sad-face illustrations, or a de-emphasised *Keep it* button.
- Fake progress (bars that crawl to 90 % then wait), fake ETAs, fake upload speeds, fake player counts, fake "approved by researchers" badges.
- Hidden or buried Delete/Export; cancel links styled as grey footnotes; confirmshaming when cancelling an upload.
- Forced display names that look like real names, pre-filled from the Windows account, or mandatory email.
- Nagging: update prompts on launch, review requests, donation banners, "what's new" popups, streaks.

**Product clutter — leave out entirely**

- Any timers, goals, daily tasks, quests, progress trees, recommended routes, mandatory play durations, or "you haven't played in 3 days" reminders.
- Game launcher chrome: news feeds, featured servers, mod packs, skins, friends lists, chat, leaderboards, achievements, splash screens with ads.
- Any overlay drawn over the game world (no in-game HUD additions, no toasts over the play area, no forced focus steals).
- Technical surfaces in the main flow: terminal logs, raw JSON, shard names, loss curves, epoch counters, stack traces. Errors are one plain sentence + one action; details live behind an optional disclosure and in a copyable diagnostics block.
- Multiple accent colours competing for attention; more than one primary button per screen; more than three actions in a result row.

**Copy sins**

- Words to avoid on user-facing screens: *shard, take, JSONL, ingest, finalize, pipeline, dataset, epoch, checkpoint, BC, eye frames, tensor, GPU, config, CLI, repo.*
- Use instead: *session, world, recording, saved, checked, share, upload, copy, folder.*
- Never blame: no "You ended the session too early" — say *"The game closed before the recording could finish."*
- Never describe the recording as *screen recording*, *video*, *screenshots*, or *game pictures*. It stores gameplay rows and coarse nearby-block views; say *"a coarse view of nearby blocks. Not screenshots or video."*
- Never over-promise: "ready to share" means the real validator passed; "uploaded" means the server acknowledged the full upload and returned a receipt; "bundle saved" means the `.zip` was written to the folder the user chose.

---

## 10. Implementation notes & open questions

- **Shell:** any Windows-first desktop shell (WinUI 3, WPF, Tauri, Electron) works with these tokens; use the native title bar, Per-Monitor-V2 DPI awareness, and Segoe UI Variable. Companion is a borderless always-on-top tool window (no taskbar button), tray icon = leaf mark; dialogs are in-window sheets/modals for accessibility and consistent theming.
- **Data location (matches the v1 crate `src/paths.rs`):** `%LOCALAPPDATA%\Ferncove\Recorder\` with `worlds\`, `sessions\`, `logs\`, `cache\`, `tmp\`, plus `profile.json`, `config.json`, and `app.lock`. Exported bundles default to `Documents\Ferncove Contributions\`. Never write inside `refweights`, `datasets`, or the game install. (The mockup shows the friendly label `Local app data › Ferncove\Recorder`.)
- **Consent record:** store agreement version (`1.0`), timestamp, and the exact text hash so a future agreement change can ask again. For each export record the Ferncove Data Grant version, its SHA-256, and the acceptance time (the v1 exporter already writes these into the bundle manifest: `consent.version`, `text_sha256`, `accepted_at_utc`). Changing either text never retroactively changes past choices.
- **Backend alignment:** the v1 crate is export-only (`.zip` bundle + Data Grant consent) and has no upload service. Ship **E0/E0-done** now; keep the Upload card, E2–E4, and receipt/removal hidden until an endpoint exists, and make Export the single primary action on the Share screen in that build. The upload variant in `mockup.html` is the ready design for that step.
- **Real validation mapping** (§7.5) matches `src/validate.rs` field names; exact quality thresholds and the Good/Has-a-note boundary are the validator's call and must not be duplicated in the UI layer. Keep the on-screen wording aligned with `assets/PRIVACY.txt` and `assets/DATA_GRANT.txt` if either text changes.
- **Retention and removal response times** (§6.8, §7.7) are placeholders that must be replaced by the project's real policy numbers before release; do not ship invented legal numbers.
- **Age gate copy** (*Under 16? Ask a parent or guardian*) needs review against the project's actual policy and local law; keep it one sentence, not a legal wall.
- **Localisation:** every string sits in a resource table from day one; allow ~35 % text expansion (German) without breaking buttons (wrap to two lines rather than truncate actions; keep primary buttons `min-width` + `white-space: nowrap` only where verified).
- **Testing checklist:** keyboard-only run of A1→D1→E0→E0-done (and A1→D1→E1→E3 once upload exists); verify an exported bundle contains no world save, logs, chat, free-text notes, or display name, and that the Data Grant hash matches `assets/DATA_GRANT.txt`; screen-reader pass on companion, saving steps, upload progress, dialogs; 200 % display scaling and 200 % text scaling; offline toggle at every step; kill the process mid-recording and mid-saving; full disk; read-only session folder; long display name (24 chars, CJK, emoji); 0 sessions / 1 session / 50 sessions in Contributions.
