// A panel's own browser window: a same-origin, script-less `window.open` document that React
// portals into. The code, sockets and audio stay in the main window. It inherits the main page's
// CSP, so nothing here needs a looser policy: stylesheets are copied as elements, no inline script.

export interface PanelWindow {
  win: Window;
  /** Slot of the title bar and slot of the panel's content. */
  header: HTMLElement;
  body: HTMLElement;
  dispose: () => void;
}

const ROOT_ATTRIBUTES = ["data-theme", "class", "lang"] as const;
const POLL_MS = 500;

/** Copy the stylesheets and keep them current (lazy chunks add some, the dev server edits them). */
function mirrorStyles(source: Document, target: Document): () => void {
  const copies = new Map<Element, Element>();
  const sync = () => {
    const wanted = new Set(source.head.querySelectorAll('style, link[rel="stylesheet"]'));
    for (const [from, to] of copies) {
      if (!wanted.has(from)) {
        to.remove();
        copies.delete(from);
      }
    }
    for (const from of wanted) {
      let to = copies.get(from);
      if (to === undefined) {
        to = target.importNode(from, true);
        // The attribute may be relative; the property is absolute.
        if ("href" in from && typeof from.href === "string") to.setAttribute("href", from.href);
        target.head.append(to);
        copies.set(from, to);
      } else if (from.tagName === "STYLE" && to.textContent !== from.textContent) {
        to.textContent = from.textContent;
      }
    }
  };
  sync();
  const observer = new MutationObserver(sync);
  observer.observe(source.head, { childList: true, subtree: true, characterData: true });
  return () => observer.disconnect();
}

/** Keep the theme attributes of <html> the same. */
function mirrorTheme(source: Document, target: Document): () => void {
  const from = source.documentElement;
  const sync = () => {
    for (const name of ROOT_ATTRIBUTES) {
      const value = from.getAttribute(name);
      if (value === null) target.documentElement.removeAttribute(name);
      else target.documentElement.setAttribute(name, value);
    }
  };
  sync();
  const observer = new MutationObserver(sync);
  observer.observe(from, { attributes: true, attributeFilter: [...ROOT_ATTRIBUTES] });
  return () => observer.disconnect();
}

/**
 * Libraries that follow a drag on the global `document` (Leaflet) would not see the pointer in
 * another window: pass the moves and releases of a drag on to the main document.
 */
function forwardDrags(target: Document): void {
  const forward = (e: MouseEvent) => {
    if (e.type === "mousemove" && e.buttons === 0) return;
    document.dispatchEvent(new MouseEvent(e.type, e));
  };
  target.addEventListener("mousemove", forward);
  target.addEventListener("mouseup", forward);
}

export function windowName(id: string): string {
  return `superhet-${id.replace(/[^a-z0-9]+/gi, "-")}`;
}

/**
 * Open the window; null when the browser blocked it. Must be called from a user gesture.
 * `onClosed` fires once when the user closes it (not on `dispose`).
 */
export function openPanelWindow(
  id: string,
  title: string,
  size: { w: number; h: number },
  onClosed: (size: { w: number; h: number }) => void,
): PanelWindow | null {
  const win = window.open(
    "",
    windowName(id),
    `popup=yes,width=${Math.round(size.w)},height=${Math.round(size.h)}`,
  );
  if (win === null) return null;
  const doc = win.document;
  // A fresh about:blank is in quirks mode; this also drops whatever a reused window showed.
  doc.open();
  doc.write("<!doctype html><html><head><meta charset='utf-8'></head><body></body></html>");
  doc.close();
  doc.title = `${title} · Superhet`;
  const root = doc.createElement("div");
  root.className = "flex h-dvh flex-col overflow-hidden bg-surface-1 text-fg";
  root.setAttribute("data-testid", "panel-window");
  const header = doc.createElement("div");
  header.className = "shrink-0";
  const body = doc.createElement("div");
  body.className = "flex min-h-0 flex-1 flex-col";
  root.append(header, body);
  doc.body.append(root);
  const stopStyles = mirrorStyles(document, doc);
  const stopTheme = mirrorTheme(document, doc);
  forwardDrags(doc);

  let done = false;
  let last = { w: size.w, h: size.h };
  const measure = () => {
    if (!win.closed && win.innerWidth > 0) last = { w: win.innerWidth, h: win.innerHeight };
  };
  // A browser drops the event listeners of every node of a closing document, those of the
  // panel's content too: take it out while the document is still alive.
  const rescue = () => {
    for (const el of [...body.children]) document.adoptNode(el);
  };
  const stop = () => {
    done = true;
    clearInterval(poll);
    stopStyles();
    stopTheme();
  };
  const check = () => {
    measure();
    if (done || !win.closed) return;
    stop();
    onClosed(last);
  };
  // `pagehide` is prompt and early enough to save the content; the poll is the safety net.
  const poll = setInterval(check, POLL_MS);
  win.addEventListener("pagehide", () => {
    if (done) return;
    measure();
    rescue();
    // Closed, or reloaded into an empty page: either way this window is over.
    setTimeout(() => {
      win.close();
      check();
    }, 0);
  });
  win.addEventListener("resize", measure);
  return {
    win,
    header,
    body,
    dispose: () => {
      if (done) return;
      stop();
      rescue();
      win.close();
    },
  };
}
