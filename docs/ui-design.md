# UI design

Status: P1. Implementation: `web/src/ui/` (kit), `web/src/shell/` (layout), tokens in `web/src/index.css`.

## Direction

A modern product UI in the spirit of NetBird, Tailscale, Linear or the Vercel dashboard. SDR#/SDR++
were references for which functions exist, not for the look. Rules:

- Calm, clean surfaces on a neutral zinc palette, one accent colour (indigo), 1px subtle borders,
  radius 8-12 px, soft shadows only on overlays (popovers, drawer, tooltips).
- Cards and sections instead of boxed default controls: pill status badges, segmented controls,
  switches, sliders with value labels, icon buttons with tooltips, designed empty states.
- Typography: Inter-style system sans stack (no font fetch), small uppercase muted section titles,
  tabular numbers for values, monospace only for frequencies and numbers.
- Light and dark are both first-class. The theme follows `prefers-color-scheme` and can be forced in
  the settings menu (system / light / dark, persisted in `localStorage`, guarded by try/catch).
  The spectrum/waterfall area stays dark in both themes.
- Subtle 150 ms transitions (disabled for `prefers-reduced-motion`), visible focus rings
  (`focus-ring` utility), no clutter. No feature is hidden for looks: everything stays reachable.

## Tokens

Raw values are CSS custom properties per theme (`:root` light, `:root[data-theme="dark"]`, and the
dark values again under `prefers-color-scheme: dark` unless `data-theme="light"`). A Tailwind v4
`@theme inline` block maps them to utilities.

- Surfaces: `surface-0` (app background), `surface-1` (bars, sidebar, cards), `surface-2` (controls,
  hover), `surface-3` (tracks, strong hover). Borders: `border`, `border-strong`.
- Text: `fg` (primary), `fg-muted` (secondary), `fg-subtle` (muted, labels, units).
- Accent: `accent`, `accent-hover`, `accent-fg`, `accent-soft` (selected backgrounds).
- Status: `success`, `warn`, `danger`, each with a `-soft` background.
- Radius `rounded-sm/md/lg` = 6/8/12 px; spacing is Tailwind's 4 px scale; `shadow-pop` for overlays.
- Fonts: `font-sans` (Inter, system-ui, ...), `font-mono` (JetBrains Mono, ui-monospace, ...).
- Breakpoints `shell` = 900 px (inspector becomes a right sheet below it: `max-shell:`) and
  `phone` = 600 px (bottom sheet and tab bar below it: `max-phone:`).
- Canvas colours live in `web/src/spectrum/palette.ts` and mirror the dark tokens.

## Layout

1. Top bar (h-12, no frequencies): wordmark, device switcher (connection dot, device id, driver,
   rate; popover with details), command palette trigger (placeholder), audio on/off with the master
   volume (`AudioController.setMasterVolume`, persisted as `superhet.audio.master.v1`), inspector
   toggle and the settings menu (theme, mouse wheel zoom/tune, keyboard shortcuts list, account).
2. Tuning strip (h-16) and VFO tab row, see "Tuning strip, VFO tabs and inspector". The inspector
   (320 px, tabs Receiver | Bookmarks | Decoders | Display | Source) sits right of the VFO row and
   spectrum; below 900 px it is a right sheet, below 600 px a bottom sheet.
3. Main: the VFO tab row above the spectrum card, which fills the rest of the column next to or
   above the decoder dock (see "Workspace"). The spectrum card
   holds spectrum above waterfall filling the remaining height, draggable splitter (keyboard:
   arrows, Home resets; stored in `localStorage`), VFO overlays with passband shading and label
   chips (paused VFOs dashed, faded, "(paused)"), the parts of the span outside the usable window
   (85 % of the sample rate) shaded with dashed edge lines, frequency axis.
   - Waterfall history: every row keeps the absolute span it was rendered with (`spectrum/history.ts`);
     the shader maps each row onto the current view, so zoom, pan and centre retunes keep the history
     (areas a row never covered show the background). Rows are resampled to a fixed 4096-texel width
     and carry their own dB mapping; history is only lost with the WebGL context or the device.
   - Click preview: hovering draws a cursor line at the frequency a click would tune to (snapped to the
     step of the active VFO, whole Hz for a centre tune), a ghost passband of the active VFO and a
     chip "145.500 000 MHz → VFO 1" (or "→ centre", "→ new VFO" with Alt/Ctrl, "(outside window)").
     A click glides the marker (150 ms ease-out) and pulses a fading line at the target, which keeps
     its frequency when the click retunes the centre. `prefers-reduced-motion` turns glide and pulse
     off. The overlay is a 2D canvas, so the preview also works without WebGL2.
   - Direct controls (`spectrum/gestures.ts`, `spectrum/interaction.ts`): the active VFO's passband
     edges are drag handles (`ew-resize`; symmetric bandwidth snapped to 100 Hz, clamped to the ends of
     the mode's bandwidth presets; a chip shows the new bandwidth while dragging; single-sideband
     modes are prepared in the math). The wheel zooms everywhere (also over a passband); Shift+wheel tunes by the current step
     (or the plain wheel does with Settings, "Mouse wheel: Tune"); Ctrl+wheel always zooms.
     A plain drag on empty spectrum/waterfall pans a zoomed view (4 px threshold, so clicks still
     tune); the frequency axis is a pan handle that never grabs a VFO. Cursors: `ew-resize` on an
     edge, `grab` on a VFO or the zoomed axis, `grabbing` while panning or dragging.
   - Keyboard (`shell/shortcuts.ts`, `shell/useShortcuts.ts`): arrows step/select, 1-6 mode, M listen,
     S squelch Auto, B bookmark, +/-/0 zoom, N new VFO, Delete remove (toast with Undo), `?` opens the
     "Keyboard shortcuts" dialog. Keys are ignored while typing, on focused sliders/splitter/digit
     readout and while a modal dialog is open; Ctrl/Alt/Meta combinations stay with the browser.
   - Usable window: outside parts are shaded (50 %), edges dashed, labelled "outside tuning window"
     (or "outside" when narrow) at the top edge, with a tooltip explaining that VFOs there are paused
     or make the daemon retune; the exact edge frequencies are flagged on the frequency axis.
   - Band plan and bookmark strip: thin category-coloured range bars, channel ticks with short labels
     (only when zoomed in enough) and bookmark flags along the top edge, hover tooltip, click tunes
     the active VFO; switchable per category in the sidebar (see `docs/bandplan.md`). The strip is
     only as tall as needed; VFO chips and labels sit below it.
4. Status bar: buffer, drift, latency, underruns, dropped (audio samples replaced by silence),
   fps. The device-side `dropped_blocks` counter is not exposed to the browser yet.

Responsive down to 375 px: below 900 px the strip wraps into two rows and the inspector is a right
sheet; below 600 px the strip keeps only the frequency, the inspector becomes a bottom sheet opened
from a bottom tab bar (touch targets of at least 44 px). The page never scrolls, in either direction.

Phone rules (below 600 px, `max-phone:`), checked by `web/e2e/zz-mobile.e2e.ts` at 375x812 and
430x932 (and on a desktop viewport) for every top-level view, which fails on horizontal overflow:

- The bottom bar shows four pinned panels plus "More"; the More sheet lists all panels and stars
  any of them onto the bar (`shell/barTabs.ts`, kept per browser profile in localStorage like the
  other display preferences). Bar and sheets respect the safe-area insets (`viewport-fit=cover`).
- The inspector sheet takes about two thirds of the screen and can be pulled up to the full height.
- Popovers (`ui/Popover.tsx`, the settings menu) become sheets at the bottom of the screen, tooltips
  are not shown, and `index.css` gives every button, select and text field a 44 px minimum height
  (dense table rows keep their small inner buttons because the whole row is the target).
- Full-screen views use one scroll area, not boxes in boxes: the ADS-B overlay has a two-row header
  (title row, then a strip of search, filters and counts that scrolls sideways), the colour legend
  is a small "Altitude" chip, and the aircraft table drops to four columns with the ICAO address
  under the callsign. The admin console lists its sections behind one button.

## Components (`web/src/ui/`)

Button (primary / secondary / ghost / danger, sm / md / lg), Chip (selectable pill), PlainButton (unstyled
button with the focus ring for composite shell controls), Popover (anchored dialog, Esc / outside
click closes), IconButton (label + tooltip, pressed),
Tooltip (CSS only, hover and focus), Select (styled native), Slider (label, value, overlay slot for
live markers), Toggle (switch), SegmentedControl (radio group, arrow keys), NumberField (typed
value, optional parse/format, arrow stepping), Section (collapsible) and Panel, Badge, Meter (bar,
marker, tick scale; can be driven imperatively), Field, EmptyState, Kbd, RowButton (selectable list
row), FrequencyReadout (digit-tunable), TextField and PasswordField (label, hint, error; show/hide
toggle), Alert (inline danger / warn / info message), Dialog (modal: portal, Esc and backdrop close,
focus trap and restore), ConfirmDialog (Dialog with cancel/confirm; information-only without
`onConfirm`), Toaster + `toasts` store (non-blocking notices: tones, replace-by-key, auto-dismiss,
polite live region, danger as alert; usable from plain TS), Logo (mark + wordmark), icons (inline SVG only), `theme.ts`.

## Tuning lock, free tuning, profiles

- The state socket (`state/`, `docs/protocol-ws.md`) is the only source of confirmed device state
  and VFOs; the controllers poll nothing (one REST read at start is the fallback). Control replies
  that carry a state document (lock, VFO create/update, profile load) are applied at once.
- Padlock (`shell/TuningLock`): pressed = user lock held. Locked: the centre readout, centre
  field and sample rate are disabled with the reason ("Locked by you. Unlock to change ..."),
  spectrum clicks and typed centre changes are refused client-side; a `409 locked` reply or a
  refused change raises one toast naming the holders. VFOs stay editable.
- Free tuning: a VFO moved outside the window makes the daemon retune (the view follows the new
  centre). With the lock held the VFO is `paused` and a toast says "Tuning locked — VFO paused
  outside the window"; a failed retune is a danger toast. Paused VFOs get a pause badge and hint in
  the list and a dashed, faded marker on the spectrum.
- Profiles (sidebar): list with name, centre, rate, VFO count and age; Load, Rename, Delete (with
  confirmation), "Save current as..." (name dialog; a name clash asks before overwriting). Loading
  a profile that would change centre or rate while locked opens a dialog with the reason and, if
  only the user lock is held, "Unlock and load".

## Auth screens (`web/src/auth/`)

Setup, login and the "cannot reach server" state share `AuthLayout`: a centred card (max 448 px,
scrolls on short screens) under the logo, in both themes, usable at 375 px. Forms use
`autocomplete` hints (`username`, `current-password`, `new-password`) so password managers work,
focus the first field and submit on Enter. Errors are inline `Alert`s or field errors; rate limiting
disables the submit button with a seconds countdown. A 401 from any request or an auth-rejected
WebSocket returns the user to the login page; sockets do not reconnect while logged out.

## Rules

- No raw `<button>` or `<select>` outside `web/src/ui/` (ESLint `no-restricted-syntax`).
- Colours only through tokens (`bg-surface-1`, `text-fg-muted`, ...); no hard-coded hex in
  components. Canvas renderers use `spectrum/palette.ts`.
- Every control has an accessible name (visible label, `aria-label` or IconButton `label`) and a
  visible keyboard focus state.
- Hot paths (spectrum, waterfall, meters) update the DOM/canvas imperatively; React state changes
  only on coarse events.
- Inline SVG icons only; no icon or UI-kit dependencies.

## Frequency readout

`FrequencyReadout` shows ten digits (0000.000.000 MHz.kHz.Hz, leading zeros dimmed). Each digit is a
`spinbutton`: wheel and ArrowUp/ArrowDown step it with carry and clamping, ArrowLeft/Right/Home/End
move focus, digit keys overwrite, Enter/F2/double-click/pencil switch to typed entry with unit
parsing. Pure arithmetic is in `ui/digits.ts`.

## Tuning strip, VFO tabs and inspector

The decided layout and its responsive rules are in `docs/design/ui-layout.md`. Code:
`shell/TuningStrip.tsx`, `shell/CentrePill.tsx`, `shell/VfoTabs.tsx`, `shell/Inspector.tsx`,
`shell/MobileTabBar.tsx`, `shell/inspector.ts` (state), `vfo/controls.tsx` (shared controls) and
`vfo/ReceiverPanel.tsx` (Receiver and Decoders tabs).

- **Strip**: the only big frequency. It always edits the selected VFO: digit wheel / typed entry,
  step select, nudge arrows, bookmark star, paused badge; mode chips (a change resets the bandwidth
  to the mode default), bandwidth, squelch with an **Auto** button and the live channel-power tick,
  and an inline S-meter (the tick and meter update their DOM outside React). With no VFO it shows
  "Create receiver". The centre pill opens the source settings popover (`shell/SourceSettings.tsx`,
  also the top of the Source tab) with the tuning lock. The pill is also a handle for the device
  centre: wheel over it steps the centre (a tenth of the span as a 1-2-5 number; Shift a hundredth,
  Ctrl half), press-and-drag left/right moves it by steps, arrow / PageUp / PageDown keys step it
  while it has focus. A thin **pan bar** on the top edge of the waterfall (`spectrum/CentreBar.tsx`)
  drags the centre with the picture: the canvas follows the pointer live (a transform, no React
  render) and the new centre is sent on release; it also works with touch and the arrow keys. A locked
  tuning or a plugin claim is announced (lock notice) instead of moving; the maths is in
  `spectrum/centreMove.ts`.
- **VFO tabs**: selected = accent, paused = dimmed with a pause icon; each tab has a listen toggle
  and a close button; "+" adds a VFO at the display centre (max 8).
- **Inspector**: `]` or the top bar button toggles it on wide screens (`superhet.inspector.open.v1`,
  guarded `localStorage`); below 900 px it is a transient sheet. Tabs follow the WAI-ARIA tab
  pattern (arrow keys, Home/End); only the open tab body is mounted. Receiver: stereo switch with
  lamp and de-emphasis (WFM), volume and mute, RDS (WFM) or CTCSS tone squelch and DTMF digits
  (NFM, AM), remove VFO; below 600 px it also holds mode, bandwidth and squelch. Decoders: the same
  decoder panels. Display: levels, zoom, band plan. Source: centre, rate, gain, ppm, lock, profiles,
  audio device.
- Auto squelch sets the squelch to the 20th percentile of the VFO's channel power over the last
  ~3 s plus 4 dB (clamped to the slider range; `vfo/model.autoSquelchDbfs`). It reads "auto" until
  the slider moves; a second click clears the squelch. With too little data a toast says so.

The active VFO is always defined: `useReceiver` selects the first VFO whenever VFOs exist and none is
selected (there is no deselect). A plain click on the spectrum retunes the active VFO (SDR#-style);
with no VFO it creates one at the click (`shell/spectrumTuning`, a view of the tuning controller
handed to the spectrum). The tuning lock behaves as before: the centre is read-only, VFOs stay
tunable and are paused outside the window.

Listening is independent of the active VFO: several VFOs can play mixed. The audio socket subscribes
to the listened VFOs plus the active one (so its meter and Auto squelch keep working), but only
listened VFOs are decoded and played. New VFOs listen by default; the set of VFOs that do not is
stored per device in `localStorage` (`superhet.listen.v1:<device>`) and pruned when a VFO is deleted.

The page itself never scrolls (`overflow-hidden` shell); the spectrum card takes the height left
between the VFO row and the status bar, and only the inspector tab bodies scroll.

## Workspace

Decoder outputs and the ADS-B view are panels (`web/src/workspace/`, ADR-0043).

- **Dock tabs**: one tab per running digital decoder of the device (mode, VFO, state dot, a short
  pulse when it decodes something), independent of the selected VFO. Selecting a VFO brings its
  decoder to the front; it never hides a floating or popped-out one.
- **Places**: *dock* (the ADS-B view: full screen), *float* over the app, or an *own window*. The
  buttons sit in the dock's tab strip, in the title bar of a floating or popped-out panel and in the
  ADS-B header. Floating panels are dragged by the title bar, resized at the bottom right corner,
  come to the front on a click and always stay inside the viewport. Window menu: "Move with arrow
  keys" / "Resize with arrow keys" (Shift: larger steps, Enter or Escape ends). Escape in a floating
  panel returns the focus to where it came from. A blocked pop-up is explained in a toast. Closing an
  own window puts the panel back where it was.
- **Sizes**: the dock has a stable height (width when side by side) and the inspector a width, both
  resizable by dragging the edge or with the arrow keys on it (Home or double click: default). The
  spectrum and waterfall keep at least 240 px of height, 360 px of width.
- **Presets**: Standard, Decoder focus, Side by side (they dock everything) and "Reset layout", in
  the window menu, the settings menu and the command palette.
- **Remembered** per browser in `localStorage` (`superhet.workspace.v1`): preset, sizes, and per
  panel its place, position and size.
- **Below 900 px** there are no floating panels or resize handles; decoders are tabs (the strip
  shows from two decoders on) and the dock takes the height of its content.

A new panel is declared anywhere in the app and needs no registration elsewhere:

```tsx
<WorkspacePanel id="tetra-monitor:1" title="TETRA monitor" defaultPlace="float"
  defaultSize={{ w: 860, h: 520 }} tab={{ label: "Monitor", detail: "VFO 1", tone: "success" }}>
  <Monitor />
</WorkspacePanel>
```

`id` must be stable across reloads. The content is mounted while visible and keeps its state when
it moves. Inside it, `usePanel()` tells the place, `usePanelStatus(text)` writes into the title bar
and `<PanelControls />` adds the window buttons to an own header.

## Band plan and bookmarks

Details in `docs/bandplan.md`. Inspector: the **Bookmarks** tab (switch "Show on spectrum", "Add bookmark...",
search and tag filter, list with edit/delete, import/export buttons) and, in the **Display** tab, **Band plan** (master
switch plus one switch per category with its colour swatch). The tuning strip has a star
("Bookmark this frequency") next to the active VFO's tuning step; it opens the add dialog prefilled
from the VFO and the band plan (frequency, mode, bandwidth, squelch, step, sub-tone and the digital
mode running on the VFO). Saving the same frequency, mode and digital mode again asks whether to
update the existing bookmark (receiver state only) or add a second one; a double submit posts once.
Loading a bookmark with a digital mode (POCSAG, APRS, ISM, M17, DMR, dPMR, NXDN, TETRA) starts that
mode like the Digital picker. Dialogs use the kit's `Dialog`/`ConfirmDialog`; the import dialog
previews counts before anything is sent and offers Merge or Replace all.
