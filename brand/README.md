# MOTIVE brand

<p><img src="logo/motive-horizontal.svg" alt="MOTIVE" height="56"></p>

**Three scenes in a row, the front one on air.** The stacked frames come from Motive's own banner: the production is a sequence of scenes, and one of them is always live. Mint, blue and indigo are the banner's colours.

This folder is the single source of MOTIVE's identity. Use these files as they are; do not redraw, re-space or
recolour them. Full guidelines: [guidelines.pdf](guidelines.pdf).

## Logo and app icon

The **logo** (`logo/`) is a flat vector: one or two flat colours, no effects. It must hold at 16 px and in one colour.
The **app icon** (`app-icon/`) is a separate artwork for the Dock, the taskbar and launchers. It may use depth, light and
glass. Never use the app icon as a logo, and never add the app icon's effects to the logo.

| Use | File |
|---|---|
| Light background | `logo/motive-horizontal.svg` · `png/motive-horizontal-1200.png` |
| Dark background | `logo/motive-horizontal-dark.svg` · `png/motive-horizontal-dark-1200.png` |
| One colour | `logo/motive-horizontal-black.svg` · `logo/motive-horizontal-white.svg` |
| Stacked | `logo/motive-vertical.svg` · `logo/motive-vertical-dark.svg` |
| Symbol only | `logo/motive-symbol.svg` (and `-dark`, `-black`, `-white`) |
| 16–24 px | `logo/motive-symbol-small.svg` · `logo/motive-symbol-small-dark.svg` · `web/favicon.svg` (adapts to dark mode) |
| Wordmark only | `logo/motive-wordmark.svg` · `logo/motive-wordmark-white.svg` |
| macOS | `app-icon/AppIcon.icns` |
| Windows | `app-icon/motive.ico` |
| Linux | `app-icon/linux/<size>/apps/motive.png` (hicolor) · `app-icon/linux/scalable/apps/motive.svg` |
| Web | `web/favicon.svg` · `web/favicon.ico` · `web/apple-touch-icon.png` · `web/icon-192.png` · `web/icon-512.png` |
| Social | `social/github-social-preview.png` (1280×640) · `social/og-image.png` (1200×630) |

## Clear space and minimum size

- Clear space on every side: **one cap height** of the wordmark.
- Smallest horizontal logo: **24 px** tall on screen, **8 mm** in print. Below that, use the symbol.
- Smallest symbol: **16 px**, using `motive-symbol-small.svg` where it exists.

## Colour

| Role | HEX | RGB | Use |
|---|---|---|---|
| Scene mint | `#0F967B` | 15, 150, 123 | The front scene on light grounds (≥ 3:1 on white). |
| Scene mint, on dark | `#5FE3C4` | 95, 227, 196 | The front scene on dark grounds. |
| Scene blue | `#3E8FD6` | 62, 143, 214 | The middle scene. |
| Scene indigo | `#5B5FD9` | 91, 95, 217 | The back scene. |
| Night ink | `#0B111B` | 11, 17, 27 | Wordmark on light; the dark ground. |

Motive's interface keeps its own signal colours (`design/direction.md`); the brand appears in the Dock, the About panel and documents, not as a UI accent.

## Typography

The wordmark is **Archivo** (wdth 112 · wght 620 · tracking +50), outlined into paths. Archivo is licensed under the
[SIL Open Font License 1.1](https://openfontlicense.org/), which allows its use in a logo. Use Archivo (text cut, width 100)
for brand documents. Product interfaces use the system font through PRISM UI.

## Do not

- Do not reorder the colours: the front scene is always mint.
- Do not use the tally red in the logo; red means "on air" in the interface and nothing else.
- Do not use the mint as a status colour: it is close to "ready" green.
- Do not stretch, rotate, outline or add effects to the logo, or place it on a ground with less than 3:1 contrast.

## Ecosystem

MOTIVE is one of four products that share a construction: one 100-unit grid, angles of 0/30/45/90°, solid shapes
with no strokes, Archivo wordmarks and one app-icon material. FORJEN, MOTIVE, AEGIS and PRISM UI each keep their
identity in their own repository.
