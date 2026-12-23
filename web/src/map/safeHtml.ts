// Leaflet renders string content of tooltips, popups and div icons as HTML. Anything that came over
// the air, from a plugin, the database or a user must go through one of these two.

/** An element showing `text` literally: for `bindTooltip`, `bindPopup` and `setContent`. */
export function textNode(text: string): HTMLElement {
  const el = document.createElement("span");
  el.textContent = text;
  return el;
}

/** `s` safe to splice into an HTML string (div icon `html`, attribution). */
export function escapeHtml(s: string): string {
  return s.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);
}
