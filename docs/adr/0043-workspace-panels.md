# ADR-0043: Workspace panels (dock, floating, own window)

**Status:** accepted (2026-12-27)

## Context

Only the decoder of the selected receiver was visible, in one dock below the spectrum whose height
followed its content. Users coming from SDR# keep several decoder windows next to the spectrum,
also on a second monitor. The live data of the app is in external stores fed by one set of sockets,
and audio plays in the main page.

## Decision

1. **A small panel system of our own** (`web/src/workspace/`), no windowing library. A panel is
   declared with `<WorkspacePanel id title ...>children</WorkspacePanel>` and is in one of three
   places: `dock` (a tab of the decoder dock, or full screen for `home="screen"` views), `float`
   (over the app) or `window` (own browser window).
2. **The content is never remounted by a move.** Each panel renders through a portal into one
   element of its own, and that element is moved between the dock, the floating frame and the body
   of the other window. State, subscriptions and canvases survive.
3. **Own windows are same-origin `window.open` documents written by the opener**, not a second copy
   of the app. They share sockets, stores, login and audio; stylesheets and the theme attributes are
   mirrored; keyboard shortcuts are attached there too; dialogs and popovers opened inside stay
   inside. They inherit the page's CSP, which is unchanged (no inline script, no new source).
4. **Drag and resize bypass React.** The element's style is written while dragging and committed to
   the workspace store on release. The app subscribes only to the layout preset.
5. **The layout is a versioned JSON document** behind a `LayoutStorage` interface (localStorage
   today, per browser). Broken or foreign data falls back to the default field by field.
6. **Below 900 px there are no floating panels**; floating ones are shown as dock tabs and their
   remembered place is kept.

## Consequences

- A browser opens windows only on a click: after a reload a popped-out panel is shown where it was
  before (dock or floating) and has to be opened again.
- Closing or reloading the main window closes the own windows; they cannot outlive it.
- A hidden or minimised main window may be throttled by the browser, which also slows timers that
  feed the own windows. Code that stops polling on `document.hidden` must ask
  `workspace.hasVisibleWindow()`.
- Panel content must not use `instanceof HTMLElement` checks on event targets, or global
  `window` / `document` listeners for things that happen inside the panel: in an own window these
  belong to another realm. Command palette, shortcut help and toasts stay in the main window.
- Libraries that follow drags on the global `document` (Leaflet) work because mouse moves of the
  other window are forwarded; touch drags in an own window are not.
- Storing the layout per user on the server only needs another `LayoutStorage`.
