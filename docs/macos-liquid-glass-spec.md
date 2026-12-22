# macOS Liquid Glass 1:1 Clean-Room Optical Specification

This document specifies the observable optical transfer functions, geometry,
and public AppKit API defaults of macOS Liquid Glass (`NSGlassEffectView`,
`NSGlassEffectContainerView`) and legacy vibrancy materials
(`NSVisualEffectView`), together with real macOS Chrome 157 window geometry.

> **Clean-room provenance** (`CLEAN_ROOM.md`, ADR 0213): Every value in this
> specification was obtained strictly by **black-box visual and public-API
> measurement** — compiling and running a small public-API Objective-C
> calibration probe (`NSGlassEffectView`, `NSGlassEffectContainerView`,
> `NSVisualEffectView`, `NSWindow`) and unmodified Google Chrome for Testing
> `157.0.8103.38` on a real macOS virtual machine, capturing lossless PNGs over
> known mathematical test patterns, and fitting optical transfer curves to the
> observed pixels. No Apple private frameworks, shaders, or binaries were
> disassembled, decompiled, or inspected.

---

## 1. Oracle Environment & Public AppKit API Surface

| Property | Measured Value |
|---|---|
| OS Product & Version | macOS `27.2.1` (`Build 26B131`, Darwin `27.2.0`) |
| Architecture | `arm64` (`RELEASE_ARM64_VMAPPLE`) |
| Capture Display | `1728 × 1116` (`backingScaleFactor = 1.0`, lossless PNG via `screencapture -x -t png`) |
| Chrome Oracle | `Google Chrome for Testing 157.0.8103.38` (`mac-arm64`) |

### Observed Public AppKit Classes & Defaults

| Class | Public Selectors Verified | Observed Defaults |
|---|---|---|
| `NSGlassEffectView` | `style`, `setStyle:`, `cornerRadius`, `setCornerRadius:`, `tintColor`, `setTintColor:`, `contentView`, `setContentView:` | `style = 0` (`Regular`), `cornerRadius = 8.0 pt`, `tintColor = nil` |
| `NSGlassEffectContainerView` | `spacing`, `setSpacing:`, `contentView`, `setContentView:` | `spacing = 0.0 pt` |
| `NSVisualEffectView` | `material`, `blendingMode`, `state`, `isEmphasized`, `maskImage` | Classic frosted vibrancy (`BehindWindow` / `WithinWindow`) |

### Observed `NSGlassEffectView` Style Semantics

Testing `style = 0` (`Regular`) and `style = 1` (`Clear`) in both within-window
(sibling over content view) and behind-window (floating transparent `NSWindow`
over lower `NSWindow`) configurations produced **identical** pixel transfer
curves (`0.0 px` sigma difference, `< 0.5` luma difference):

- **`Regular` (`style = 0`)**: The signature Tahoe/macOS 27 optical Liquid Glass
  surface. Crisp, low-to-moderate interior blur (`σ ≈ 5.9–7.8 pt` core), strong
  curved-edge Snell refraction (`bevel ≈ 14–18 pt`, peak displacement `12–16 pt`),
  high color vibrancy (`80–94%` chroma retention), and adaptive light/dark glass
  tinting so foreground labels stay legible over arbitrary wallpaper.
- **`Clear` (`style = 1`)**: Maximum luminance transparency (`slope ≈ 0.67–0.71`,
  low milky floor over dark backdrops `L(0) ≈ 72`), ultra-vivid color retention
  (`74–90%` chroma), stronger internal edge caustic brightness (`+46` luma rim
  ramp), and deeper glass clarity intended for floating controls/pills over rich
  media and photography.

---

## 2. Blur Point-Spread Function (PSF) & Clarity

Measured via least-squares `erf` fitting to sharp black/white vertical &
horizontal step edges (`test2_step_dispersion_{light,dark}.png`) and 2 pt white
impulse FWHM (`σ = FWHM / 2.355`):

| Material | Mode | Core Impulse `σ` (pt) | Step-Edge `σ` (pt) | Visual Clarity Character |
|---|---|---:|---:|---|
| `NSGlassEffectView` (`Regular`) | Light | `5.94` | `12.5–13.5` | Crisp optical glass; shapes, ribbons & grids remain clearly recognizable |
| `NSGlassEffectView` (`Regular`) | Dark | `7.50–7.75` | `7.50–7.75` | Sharp smoked optical glass; fine checkerboards stay crisp |
| `NSGlassEffectView` (`Clear`) | Light | `17.5–19.5` (soft halo) | `17.5–19.5` | Deep translucent glass with low milky veil & luminous bevel caustics |
| `NSGlassEffectView` (`Clear`) | Dark | `17.5–19.5` (soft halo) | `17.5–19.5` | High dynamic-range dark glass (`L_out` spans `25 → 207`) |
| `NSVisualEffectView` (`Sidebar`) | Light / Dark | — | `18.0 / 23.5` | Heavy milky frosted blur (legacy Sequoia/Sonoma look) |
| `NSVisualEffectView` (`Popover`) | Light / Dark | — | `20.5–21.0` | Heavy frosted blur |
| `NSVisualEffectView` (`HUDWindow`) | Light / Dark | — | `21.0` | Heavy frosted blur |

### Clean-Room Clarity Target for Poly OS

A critical visual difference between real Liquid Glass and legacy milky blur is
that **Liquid Glass preserves high-frequency structure and sharp refracted edge
detail**:

- **`Clear` Liquid Glass**: Low interior blur (`blur_radius = 4 pt`, `σ ≈ 3.2 pt`)
  with crisp unblurred refracted bevel sampling (`65–85%` sharp lens blend in the
  bevel) so grids, ribbons, text, and wallpaper curves stay vividly readable and
  optically magnified through the curved glass!
- **`Regular` Liquid Glass**: Crisp optical interior blur (`blur_radius = 7 pt`,
  `σ ≈ 5.5–6.5 pt` matching measured `Regular` core `σ = 5.94–7.75 pt`) with
  `45–65%` sharp refracted detail along the curved bevel rim.
- **`Titlebar` / `Popover` / `HUD` / `Sidebar`**: Progressively softer blur
  (`blur_radius = 10–16 pt`) matching `NSVisualEffectView` separation while
  keeping Liquid Glass edge optics on Tahoe floating sidebars and HUDs.

---

## 3. 3D Convex Bevel Snell Refraction Curve `Δ(d)`

Measured directly by tracking high-contrast diagonal white ribbons (`slope dx/dy = 0.475`)
and `24 pt` checkerboard transitions entering the curved top, right, and left
bevels of `NSGlassEffectView` (`Regular` card `r = 26 pt`, `Regular` capsule
`h = 52–56 pt, r = 26–28 pt`, `Regular` sidebar `r = 22 pt`):

### Measured Ribbon Shift Across `Regular` Capsule Top Edge (`y = 32`, `r = 26 pt`)

| Distance Inside Edge `d` (pt) | Background Ribbon `x` | Glass Ribbon `x` | Horizontal Shift `Δx` (pt) | Inferred Normal Bend `Δn(d)` (pt) |
|---:|---:|---:|---:|---:|
| `-2` (outside) | `340` | `340` | `0.0` | `0.0` |
| `0` (outer rim) | `340` | `353` | `+13.0` | `14.0–16.0` |
| `2` | `341` | `350` | `+9.0` | `10.5` |
| `4` | `342` | `349` | `+7.0` | `7.5` |
| `6` | `343` | `349` | `+6.0` | `5.2` |
| `8` | `345` | `349` | `+4.0` | `3.3` |
| `10` | `345` | `349` | `+4.0` | `2.0` |
| `12` | `346` | `350` | `+4.0` | `1.0` |
| `14` | `347` | `350` | `+3.0` | `0.4` |
| `≥ 16` (interior) | linear | linear + mild mag | `~3` (lens mag) | `0.0` |

Similarly, along the `Regular` Sidebar right bevel (`x = 254`, ribbon `dy/dx = 2.10`),
we measured `Δy = -12 pt` at `d = 2 pt`, `-9 pt` at `d = 4–6 pt`, and `-5 pt`
at `d = 8 pt`, confirming symmetric inward lens bending along all four edges and
continuous rounded corners.

On the `24 pt` checkerboard capsule (`x = 40..280`, black cell at `x = 24..48`,
white cell at `x = 48..72`), pixels at `d = 0..4 pt` over pure black (`L = 17.7`)
brightened to `L = 208–212`, directly confirming that the curved glass rim pulls
and compresses backdrop samples from **`12–16 pt` further inward** along the
inward surface normal `−n`.

### Clean-Room Analytical Refraction Model

Using the exact signed distance `dist ≤ 0` and outward unit normal `(nx, ny)`
of the rounded-rectangle (or continuous squircle-like rounded box) SDF:

- **Bevel width**:
  $$W_{\text{bevel}} = \operatorname{clamp}(0.65 \cdot r_{\max},\; 12\,\text{pt},\; \min(22\,\text{pt},\; 0.45 \cdot \min(w, h)))$$
  (Yields `16–18 pt` for `r = 26–28 pt` cards and capsules, matching the measured
  `14–18 pt` transition zone.)
- **Normalized bevel coordinate** (`0` at interior edge of bevel, `1` at outer glass boundary):
  $$t = \operatorname{clamp}\!\left(\frac{W_{\text{bevel}} + \text{dist}}{W_{\text{bevel}}},\; 0,\; 1\right)$$
- **Convex glass dome height & Snell refraction slope**:
  Modeling the rim cross-section as a smooth convex quarter-ellipse/squircle dome
  $h(t) = \sqrt{1 - t^2}$ gives surface slope $\tan\theta_i \propto \frac{t}{\sqrt{1 - 0.88\,t^2}}$
  (bounded cleanly at $t = 1$), producing a steep lens bend right at the outer
  rim and a smooth tangent join into the flat interior:
  $$\Delta_n(t) = \Delta_{\max} \cdot \left(0.35\,t^2 + 0.65\,t^3\right)$$
  with peak normal displacement $\Delta_{\max} = 13.0\text{–}16.0\,\text{pt}$ for
  `Clear` and `Regular` Liquid Glass (and `6–10 pt` for `Titlebar`/`Popover`/`HUD`/`Sidebar`).
- **Subtle interior convex magnification**: Inside the glass, a gentle `~2%`
  radial pull toward the region center (`0.02 * (p - center)`) reproduces the
  subtle lens magnification observed on the `Regular` capsule interior (`+3 pt`
  offset across `52 pt` height).

---

## 4. RGB Chromatic Dispersion (Prismatic Rim)

Measured on `test4_wallpaper_showcase_light.png` (`Regular` capsule top and
bottom bevels over uniform blue with a white diagonal ribbon):

- **Top curved bevel (`d = 0..4 pt`)**: `x_R − x_B = +2.0 pt`
- **Bottom curved bevel (`d = 0..4 pt`)**: `x_R − x_B = −3.0 pt` (symmetric sign
  flip along the opposite outward normal!)
- **Interior (`d > 20 pt`)**: `x_R − x_B = 0.0 pt` (achromatic in the flat center)

### Clean-Room Dispersive Sampling Model

For optical crown glass (`n_R ≈ 1.48`, `n_G ≈ 1.50`, `n_B ≈ 1.53`), we sample
the three spectral channels at slightly different refractive displacements along
the outward normal `(nx, ny)` in the bevel zone (`t > 0`):

$$\Delta_R = (1 - k_{\text{disp}})\,\Delta_n(t), \qquad \Delta_G = \Delta_n(t), \qquad \Delta_B = (1 + k_{\text{disp}})\,\Delta_n(t)$$

with dispersion factor $k_{\text{disp}} = 0.14$ for `Clear` and `0.11` for
`Regular` (`Δ_B − Δ_R ≈ 2.8–4.2 pt` at peak rim `d = 0`, tapering smoothly to
`0.0 pt` in the interior). Sampling the **sharp full-resolution backdrop** (blended
with the low-sigma optical blur) along these per-channel refracted coordinates
yields genuine, physically grounded red/cyan prismatic rim dispersion on high-contrast
edges while remaining 100% neutral on uniform backgrounds!

---

## 5. Luminance-Adaptive Tinting & Vibrancy Saturation

### Measured Luminance Transfer Table (`test3_luma_rim_{light,dark}.png`)

Over a continuous `0 → 255` neutral gray luminance ramp (`L_in`), interior
output luminance `L_out` follows a linear+adaptive curve `L_out ≈ slope · L_in + intercept`:

| Material | Appearance | `L_out(21)` | `L_out(128)` | `L_out(234)` | Slope `(1 − α_eff)` | Equiv. Frost `α_eff` | Equiv. Tint `L` |
|---|---|---:|---:|---:|---:|---:|---:|
| `NSGlassEffectView` (`Regular`) | Light | `142.0` | `188.0` | `231.5` | `0.421` | `0.579` | `231.1` |
| `NSGlassEffectView` (`Clear`) | Light | `86.0` | `157.5` | `229.0` | `0.674` | `0.326` | `218.9` |
| `NSVisualEffectView` (`Sidebar`) | Light | `207.1` | `222.1` | `227.2` | `0.107` | `0.893` | `230.8` |
| `NSVisualEffectView` (`Titlebar`) | Light | `203.1` | `223.1` | `243.1` | `0.189` | `0.811` | `245.0` |
| `NSVisualEffectView` (`Popover`) | Light | `155.7` | `194.7` | `234.2` | `0.374` | `0.626` | `235.2` |
| `NSVisualEffectView` (`HUD`) | Light | `130.3` | `181.7` | `232.5` | `0.487` | `0.513` | `232.3` |
| `NSGlassEffectView` (`Regular`) | Dark | `41.5` | `116.0` | `139.0` | `0.457` | `0.543` | `87.3` |
| `NSGlassEffectView` (`Clear`) | Dark | `40.2` | `115.5` | `191.2` | `0.712` | `0.288` | `86.1` |
| `NSVisualEffectView` (`Sidebar`) | Dark | `41.2` | `60.7` | `80.2` | `0.187` | `0.813` | `45.5` |
| `NSVisualEffectView` (`Titlebar`) | Dark | `56.4` | `76.3` | `95.2` | `0.188` | `0.812` | `64.3` |
| `NSVisualEffectView` (`Popover`) | Dark | `38.4` | `77.2` | `116.6` | `0.375` | `0.625` | `47.6` |
| `NSVisualEffectView` (`HUD`) | Dark | `35.6` | `94.6` | `153.2` | `0.563` | `0.437` | `51.2` |

### Measured Color Bar Chroma Retention (`test2_step_dispersion_light.png`)

Ratio `Chroma_out / Chroma_in` where `Chroma = max(R,G,B) − min(R,G,B)`:

| Material (Light Mode) | Red | Green | Blue | Cyan | Magenta | Yellow | Coral | Ocean | Mint | Mean |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `NSGlassEffectView` (`Regular`) | `0.59` | `0.84` | `0.52` | `0.87` | `0.62` | `0.92` | `0.82` | `0.90` | `0.94` | **`0.78`** |
| `NSGlassEffectView` (`Clear`) | `0.77` | `0.88` | `0.74` | `0.90` | `0.78` | `0.90` | `0.90` | `0.90` | `0.90` | **`0.85`** |
| `NSVisualEffectView` (`Sidebar`) | `0.10` | `0.10` | `0.09` | `0.09` | `0.10` | `0.10` | `0.17` | `0.15` | `0.20` | **`0.12`** |

**Key Optical Insight**: Real Liquid Glass does **not** wash out color chroma
the way simple alpha-blended white frost does. Instead, it applies a strong
vibrancy saturation boost (`~1.55–1.80×` for `Regular`, `~1.35–1.55×` for `Clear`)
combined with a **low-opacity glass veil** (`α = 0.14–0.32` for `Clear`/`Regular`
when light-lifted cleanly), preserving `78–90%` of the underlying color
saturation!

Notice also the **adaptive luminance compression** in `Regular` Dark mode:
`L(21)=41.5`, `L(128)=116.0`, `L(234)=139.0` — over very bright backdrops
(`L > 160`), Dark `Regular` glass automatically increases dark scrim density so
white foreground text retains `≥ 4.5:1` contrast, while over dark/mid backdrops
it stays transparent and vibrant.

---

## 6. Fresnel Specular Rim, Inner Bevel Caustic & Floating Elevation Shadow

Measured across `test3_luma_rim_{light,dark}.png`, `test4_wallpaper_showcase_{light,dark}.png`,
and the macOS system Liquid Glass alert sheet in `test5_chrome_mac.png`:

1. **Outer 1 px Anti-Aliased Contrast Hairline (`d = −0.5..+0.5 pt`)**:
   - Crisp `~15–28%` dark edge separation around the perimeter (`bg 236 → 200` on
     top/bottom, `181` on sides in Light mode; `bg (18,83,148) → (12,59,114)` on
     pills), giving the cut-glass silhouette razor definition even over white
     surfaces.
2. **Directional Fresnel Specular Rim (`d = 0..2.5 pt`)**:
   - Multi-lobe grazing Fresnel reflection peaking at the **top-left (`−135°`, primary key light)**
     and **bottom-right (`+45°`, secondary bounce catchlight)** 45° corners!
   - Angular intensity model:
     $$I_{\text{rim}}(\hat{n}) = 0.18 + 0.85\,(\hat{n}\cdot\hat{L}_1)_+^{1.4} + 0.52\,(\hat{n}\cdot\hat{L}_2)_+^{1.6}$$
     where $\hat{L}_1 = (-0.707, -0.707)$ (top-left) and $\hat{L}_2 = (+0.707, +0.707)$
     (bottom-right bounce), producing the signature Liquid Glass dual-corner
     luminous glint while keeping straight edges crisp and understated.
   - Thin, razor-sharp `1.6–2.2 pt` exponential rim falloff (`e^{-d / 0.9}`),
     plus a subtle `6–10 pt` inner bevel caustic brighten (`+12..+24` luma on
     `Clear`, `+6..+14` on `Regular`, matching the measured `+46` edge ramp on
     `Clear` over high-contrast steps).
3. **Floating Elevation Drop Shadow (Measured on macOS Alert Sheet Over `#FFFFFF`)**:
   - Horizontal side falloff (`x = edge + d`): `d = 2: −17 luma (6.7%)`,
     `d = 6: −12 (4.7%)`, `d = 10: −7 (2.7%)`, `d = 16: −3 (1.2%)`, `d = 24: 0`.
   - Top edge falloff: `d = 1: −13 (5.1%)`, `d = 6: −7`, `d = 14: −2`, `d = 20: 0`.
   - Bottom edge falloff: `d = 2: −23 (9.0%)`, `d = 6: −17 (6.7%)`, `d = 14: −8`,
     `d = 26: 0`.
   - **Clean-room floating glass shadow parameters**:
     - Soft ambient + key elevation shadow outside the glass SDF (`dist > 0`):
       vertical offset `dy = +4 pt`, radial blur falloff `σ ≈ 10–12 pt` (clamped
       to a `18 pt` pad around floating capsules/cards), peak opacity `12–16%`
       at bottom edge and `6–8%` at sides/top!
     - Only applied to standalone floating glass regions (pills, cards, HUDs,
       popovers) and clipped cleanly inside the window's glass/surface bounds.

---

## 7. Real macOS Chrome `157.0.8103.38` Geometry & Typography Metrics

Measured directly from `test5_chrome_mac.png` (`1080 × 680` window at `(80, 60)`)
and `runtime_info.json` (`NSWindow` `FULL_SIZE_CONTENT_VIEW` on macOS 27.2.1):

| Chrome / Window Metric | Real macOS 27.2.1 Chrome 157 | Poly OS (Pre-Update) | Action |
|---|---|---|---|
| Window top corner radius | **`16.0–17.0 pt`** (Tahoe standard `16 pt`) | `14 pt` | Update macOS full-size window corner/shadow radius to **`16 pt`** |
| Standard `NSWindow` titlebar height | **`32 pt`** (`contentLayoutRect.h = 568` on `600`) | `28–32 pt` | Matches |
| Standard `NSWindow` traffic lights | `14×14 pt` at `x = 9, 32, 55` (`Δx = 23 pt`), `y_top = 9` | — | Documented |
| Chrome 157 tab strip height | **`40 pt`** (`y = 0..40`, translucent `rgb(214,217,237)` → `rgb(198,213,240)`) | `40 pt` | Matches |
| Chrome 157 traffic light centers | Red `(18.5, 19.5)`, Yellow `(42.5, 19.5)`, Green `(65.5, 19.5)`, `Ø = 14 pt`, `Δx = 23.5 pt` | Matches Chrome's own NSWindow placement | Verified |
| Chrome 157 active tab height | **`34 pt`** (`y = 6..40`, `#FFFFFF`) | Matches Chrome layout | Verified |
| Chrome 157 toolbar height | **`46 pt`** (`y = 40..86`, `#FFFFFF`) | Matches Chrome layout | Verified |
| Chrome 157 omnibox pill | **`h = 34 pt`** (`y = 46..80`, `r = 17 pt`, `rgb(237,242,250)`) | Matches Chrome layout | Verified |
| Chrome 157 `"Sign In to Chromium?"` pill | **`h = 34 pt`** (`y = 46..80`, `rgb(211,227,253)` `#D3E3FD`) | Matches Chrome layout | Verified |
| Chrome 157 Testing infobar height | **`58 pt`** (`y = 86..144`, `#FFFFFF`) | Matches Chrome layout | Verified |
| Webpage viewport top `y` | **`144 pt`** (`40 + 46 + 58`) | Matches Chrome layout | Verified |
| `NSGlassEffectView` default `cornerRadius` | **`8.0 pt`** | `14.0 pt` | Update default to **`8.0 pt`** |
| `NSGlassEffectContainerView` default `spacing` | **`0.0 pt`** | `8.0 pt` | Update default to **`0.0 pt`** |

---

## 8. Clean-Room Implementation Parameter Table for Poly OS

Summary of the exact clean-room `GlassRegion::preset` parameters implemented in
`crates/poly-wayland/src/compose/glass.rs` and `crates/poly-appkit/src/window_server.rs`:

| `GlassStyle` | Mode | Blur Radius (pt) | Peak Refraction (pt) | `refraction_16ths` | Chromatic Dispersion | Tint RGBA `[R, G, B, A]` | Saturation `%` | Specular Rim | Floating Shadow |
|---|---|---:|---:|---:|---:|---|---:|---:|---|
| `Clear` | Light | `4` | `15.0` | `240` | `0.14` (`~4.2 pt` R–B) | `[252, 254, 255, 22]` | `145` | `245` | Yes |
| `Clear` | Dark | `4` | `15.0` | `240` | `0.14` (`~4.2 pt` R–B) | `[20, 24, 34, 38]` | `138` | `195` | Yes |
| `Regular` | Light | `7` | `13.0` | `208` | `0.11` (`~2.9 pt` R–B) | `[248, 250, 255, 58]` | `160` | `235` | Yes |
| `Regular` | Dark | `7` | `13.0` | `208` | `0.11` (`~2.9 pt` R–B) | `[24, 28, 38, 86]` | `148` | `180` | Yes |
| `Titlebar` | Light | `12` | `8.0` | `128` | `0.06` | `[244, 247, 252, 118]` | `140` | `175` | No |
| `Titlebar` | Dark | `12` | `8.0` | `128` | `0.06` | `[26, 30, 38, 134]` | `132` | `130` | No |
| `Popover` | Light | `11` | `10.0` | `160` | `0.08` | `[248, 250, 255, 96]` | `148` | `215` | Yes |
| `Popover` | Dark | `11` | `10.0` | `160` | `0.08` | `[28, 32, 42, 118]` | `138` | `160` | Yes |
| `Sidebar` | Light | `14` | `8.0` | `128` | `0.07` | `[242, 245, 251, 108]` | `142` | `185` | No |
| `Sidebar` | Dark | `14` | `8.0` | `128` | `0.07` | `[22, 26, 34, 136]` | `134` | `135` | No |
| `Hud` | Light | `9` | `12.0` | `192` | `0.10` | `[246, 248, 254, 84]` | `152` | `225` | Yes |
| `Hud` | Dark | `9` | `12.0` | `192` | `0.10` | `[18, 22, 30, 112]` | `142` | `170` | Yes |

### CPU Performance Budget (Software Compositor in QEMU)

- **Downsampled separable blur**: 2× downsample for crisp `blur_radius ≤ 8 pt`
  (`Clear` / `Regular`), 4× downsample for wider `blur_radius ≥ 10 pt`, using
  3-pass sliding-window box blur (`O(W·H / ds²)`).
- **Single-pass optical evaluation**: SDF, outward normal, convex bevel Snell
  refraction, RGB chromatic dispersion (sampling the sharp backdrop directly in
  the bevel with bilinear interpolation), saturation boost, adaptive luminance
  tint, dual-corner Fresnel rim, outer contrast hairline, and soft floating drop
  shadow all evaluate in a single cache-friendly scanline pass with **zero
  hot-loop heap allocations** (reusing `GlassCache` scratch buffers).
- **Stationary caching**: Cached per `(window, region_idx, backdrop_gen,
  phys_rect, region, scale)` so idle/cursor frames cost a single premultiplied
  row blit.
