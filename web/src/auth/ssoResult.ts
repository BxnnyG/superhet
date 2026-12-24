// What the server appends to `/` when the browser comes back from connecting an identity.

/** The outcome in the address bar, if any; it is removed so a reload does not repeat it. */
export function takeSsoResult(): { linked: boolean; error: string | null } | null {
  const params = new URLSearchParams(window.location.search);
  const linked = params.get("oidc_linked") === "1";
  const error = params.get("oidc_error");
  if (!linked && error === null) return null;
  params.delete("oidc_linked");
  params.delete("oidc_error");
  const rest = params.toString();
  window.history.replaceState(
    window.history.state,
    "",
    `${window.location.pathname}${rest ? `?${rest}` : ""}${window.location.hash}`,
  );
  return { linked, error };
}
