# TaskGov — The Wiii Lab Brand System

**TaskGov** is a deterministic Windows systems instrument from **The Wiii Lab** (`https://github.com/the-wiii-lab`). Its brand identity extends the canonical **Wiii + Neko Peek** visual system (*"A capable little companion that protects the work around you"*) with TaskGov's signature **Persimmon Lacquer Governor Equilibrium Arc**.

## Canonical Geometry (`viewBox="0 0 256 256"`)

1. **Neko Peek Core Silhouette** (100% faithful Bézier curves from `meiiie/wiii` `neko-peek-mark.svg`, positioned at `translate(10 48) scale(0.76)`):
   - Warm-ivory cat head (`#F5F0E6` Milk) with softly rounded asymmetric ears.
   - Two widely spaced graphite capsule eyes (`#2A2928` Cocoa).
   - Curled graphite tail wrapping behind and sweeping across the foreground (`#2A2928` / `#454241` on Light surfaces; `#666363` / `#858080` lifted graphite on Dark surfaces).
   - Zero facial clutter: strictly no mouth, nose, whiskers, paws, blush, or costumes.
2. **TaskGov Governor Equilibrium Arc & Node** (placed cleanly outside the face per `BRAND_SYSTEM.md` §6):
   - Calibrated circular arc centered at `(110, 148)` with radius `R = 112`, sweeping `-76°` -> `+2°` (`M 137.1 39.3 A 112 112 0 0 1 221.9 151.9`), rounded caps (`stroke-width="10"`).
   - Single solid Persimmon Lacquer equilibrium beacon at `-38°` (`cx="198.3" cy="79.0" r="14.5"`).
   - Color: `#E85B3F` on dark surfaces (`oklch(0.655 0.195 27)`), `#D64227` on light ceramic surfaces (`oklch(0.555 0.205 27)`).

## Canonical Source Files

- `source-assets/taskgov-mark.svg` — flat emblem for light ceramic surfaces.
- `source-assets/taskgov-mark-on-dark.svg` — flat emblem for dark obsidian surfaces.
- `source-assets/taskgov-app-icon.svg` — universal `256×256` dark-obsidian squircle OS icon (high contrast on both Light and Dark Windows 11 taskbars, Start menu, installer, and favicons).
- `source-assets/taskgov-hero-dark.svg` & `source-assets/taskgov-hero-light.svg` — `1120×248` Wiii Lab README hero banners.
- `taskgov.ico` — multi-resolution Windows icon (`16, 20, 24, 32, 48, 64, 128, 256 px`) rendered deterministically from `taskgov-app-icon.svg`.

## Motion & State Discipline

- On initial arrival in `wtm web`, Neko performs a single quiet capsule-eye blink (`prefers-reduced-motion: reduce` disables it completely). Never loop or bob perpetually.
- When Protection Mode transitions between Preview and Protecting, the Persimmon Lacquer equilibrium node responds smoothly; failure states are communicated via UI typography and semantic tokens, never by altering Neko's expression.
