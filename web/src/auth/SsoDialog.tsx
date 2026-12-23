import { useCallback, useState, type SyntheticEvent } from "react";
import { LoadState } from "../admin/common";
import { useLoad } from "../admin/useLoad";
import { formatDateTime, formatRelative } from "../format";
import { HttpError, describeHttpError } from "../http";
import { Alert, Button, Dialog, PasswordField, toasts } from "../ui";
import { leaveTo } from "./leave";
import { notifyUnauthorized, verifySession } from "./session";
import { createSsoApi, type SsoApi } from "./ssoApi";

/** Connect or disconnect one's own single sign-on identity. */
export function SsoDialog({ onClose, api: injected }: { onClose: () => void; api?: SsoApi }) {
  const [api] = useState(() => injected ?? createSsoApi());
  const load = useCallback((s: AbortSignal) => api.get(s), [api]);
  const account = useLoad(load);
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [passwordError, setPasswordError] = useState<string | null>(null);

  const data = account.data;
  const connected = (data?.identities.length ?? 0) > 0;
  const blocked = !data
    ? null
    : !data.hasPassword
      ? "This account has no password, so it can only sign in through single sign-on. Ask an administrator to set one if you want to change this."
      : connected && !data.localLogin
        ? "Password sign-in is switched off, so disconnecting would lock you out."
        : null;
  const provider = data?.name ?? "single sign-on";

  const submit = async (e: SyntheticEvent) => {
    e.preventDefault();
    if (busy) return;
    setError(null);
    setPasswordError(null);
    if (password === "") {
      setPasswordError("Enter your current password.");
      return;
    }
    setBusy(true);
    try {
      if (connected) {
        await api.disconnect(password);
        setPassword("");
        toasts.push({ tone: "success", title: "Single sign-on disconnected" });
        account.reload();
        // Disconnecting ends this session too if it came from single sign-on.
        void verifySession();
      } else {
        leaveTo(await api.connect(password));
        return;
      }
    } catch (err) {
      if (err instanceof HttpError && err.code === "unauthenticated") {
        notifyUnauthorized();
        return;
      }
      if (err instanceof HttpError && err.code === "invalid_credentials") {
        setPasswordError("The current password is not correct.");
      } else {
        setError(describeHttpError(err));
      }
    }
    setBusy(false);
  };

  return (
    <Dialog title="Single sign-on" onClose={onClose}>
      <LoadState loading={account.loading} error={account.error} onRetry={account.reload} />
      {data && (
        <form onSubmit={submit} noValidate className="flex flex-col gap-4">
          {error && <Alert>{error}</Alert>}
          {connected ? (
            <ul
              className="flex flex-col divide-y divide-border rounded-lg border border-border"
              aria-label="Connected identities"
            >
              {data.identities.map((i) => (
                <li key={`${i.issuer} ${i.subject}`} className="min-w-0 px-3 py-2.5 text-xs">
                  <p className="break-all text-sm font-medium">{i.email ?? i.subject}</p>
                  <p className="break-all text-fg-muted">{i.issuer}</p>
                  <p className="text-fg-muted">
                    Connected {formatDateTime(i.linkedAtMs)}
                    {i.lastLoginMs ? ` · last sign-in ${formatRelative(i.lastLoginMs)}` : ""}
                  </p>
                </li>
              ))}
            </ul>
          ) : (
            <p className="text-sm text-fg-muted">
              Connect your account to {provider} to sign in there instead of typing your password.
              Your role does not change by connecting.
            </p>
          )}
          {blocked ? (
            <Alert tone="info">{blocked}</Alert>
          ) : (
            <PasswordField
              label="Current password"
              name="current-password"
              autoComplete="current-password"
              value={password}
              error={passwordError}
              onChange={(e) => setPassword(e.target.value)}
            />
          )}
          <div className="flex flex-wrap justify-end gap-2">
            <Button onClick={onClose}>{blocked ? "Close" : "Cancel"}</Button>
            {!blocked && (
              <Button type="submit" variant={connected ? "danger" : "primary"} disabled={busy}>
                {connected ? "Disconnect" : `Connect to ${provider}`}
              </Button>
            )}
          </div>
        </form>
      )}
    </Dialog>
  );
}
