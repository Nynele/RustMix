# RustMix CSS-Subset Theming Guide

RustMix supports built-in themes (**Fluent (Default)** and **Material 3 Expressive**) plus user-created `.css` theme files stored in:

```text
%APPDATA%\RustMix\themes\
```

*(Falls back to `%LOCALAPPDATA%\RustMix\themes\` if `APPDATA` is unset.)*

## Honest Scope: CSS Subset Only

Native **WinUI 3 XAML** cannot execute browser CSS, DOM layout, cascading rules, media queries, animations, or arbitrary selectors. RustMix therefore ships a **strict CSS-subset parser** (`apps/rustmix-winui/src/theme.rs`) that parses only:

- `/* ... */` comments
- `:root { --rmx-*: value; }` design tokens
- Four component selectors with a small set of mapped properties:
  - `.rmx-card`: `border-radius`, `padding`, `background-color`, `border-color`
  - `.rmx-control`: `border-radius`, `background-color`, `border-color`, `color`
  - `.rmx-slider`: `height` (track height), `width` (thumb size), `accent-color`
  - `.rmx-meter`: `color` (active meter), `background-color` (inactive meter)

Unsupported selectors, unknown properties, or invalid values produce clear line-numbered validation errors in **Settings → Themes**, and the app automatically falls back to the selected built-in theme without crashing.

## Supported Color Formats

- `#rgb` (e.g. `#f72`)
- `#rrggbb` (e.g. `#ff7a1a`)
- `#rrggbbaa` (e.g. `#221a15e8`)
- `rgb(r, g, b)`
- `rgba(r, g, b, a)` (`a` in `0.0..=1.0`)

## Documented `--rmx-*` Tokens

| Token | Type / Range | Description |
| --- | --- | --- |
| `--rmx-accent` | Color | Primary brand / active accent color |
| `--rmx-bg-card` | Color | Card container background |
| `--rmx-bg-surface` | Color | Window base tonal surface |
| `--rmx-bg-surface-container` | Color | Elevated menu / flyout surface |
| `--rmx-bg-surface-high` | Color | High-emphasis tonal container |
| `--rmx-bg-subtle` | Color | Inner control / track background |
| `--rmx-border` | Color | Card and control border color |
| `--rmx-text-primary` | Color | Primary foreground text |
| `--rmx-text-muted` | Color | Secondary / muted foreground text |
| `--rmx-danger` | Color | Mute / destructive / error color |
| `--rmx-meter-active` | Color | Level meter active primary fill color |
| `--rmx-meter-tertiary` | Color | Level meter high-level tertiary fill color |
| `--rmx-meter-clip` | Color | Level meter clip color (red reserved for mute/clip) |
| `--rmx-meter-inactive` | Color | Level meter inactive tonal track color |
| `--rmx-radius-card` | `0px..=48px` | Corner radius for cards (26px in M3 Expressive) |
| `--rmx-radius-control` | `0px..=999px` | Corner radius for buttons, dropdowns, and rows |
| `--rmx-radius-pill` | `0px..=999px` | Corner radius for pill controls / badges |
| `--rmx-card-padding` | `4px..=40px` | Inner padding for cards |
| `--rmx-slider-track-height` | `2px..=20px` | Thickness of sliders |
| `--rmx-slider-thumb-size` | `10px..=36px` | Diameter of slider thumbs |
| `--rmx-font-scale` | `0.8..=1.3` | Global font scale multiplier |
| `--rmx-font-size-title` | `16px..=42px` | Page title font size |
| `--rmx-font-size-body` | `10px..=22px` | Standard body font size |
| `--rmx-motion-duration-ms` | `0ms..=800ms` | Transform/opacity transition duration |
| `--rmx-reduced-motion` | `true` / `false` | Disables decorative transitions when `true` |
| `--rmx-meter-style` | `fluent` / `expressive` | Standard Fluent bars or thick rounded M3 Expressive tonal bars |
| `--rmx-meter-width` | `4px..=24px` | Width of the vertical level meter bar |
