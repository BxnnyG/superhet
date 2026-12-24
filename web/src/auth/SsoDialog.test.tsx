import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { HttpError } from "../http";
import { toasts } from "../ui";
import { leaveTo } from "./leave";
import { SsoDialog } from "./SsoDialog";
import type { SsoAccount, SsoApi } from "./ssoApi";
import { takeSsoResult } from "./ssoResult";

vi.mock("./leave", () => ({ leaveTo: vi.fn() }));

const IDENTITY = {
  issuer: "https://idp.example.org",
  subject: "sub-1",
  email: null,
  linkedAtMs: 1_700_000_000_000,
  lastLoginMs: null,
};

const account = (over: Partial<SsoAccount> = {}): SsoAccount => ({
  enabled: true,
  name: "Example ID",
  hasPassword: true,
  localLogin: true,
  identities: [],
  ...over,
});

function api(data: SsoAccount, over: Partial<SsoApi> = {}): SsoApi {
  return {
    get: vi.fn().mockResolvedValue(data),
    connect: vi.fn().mockResolvedValue("https://idp.example.org/authorize"),
    disconnect: vi.fn().mockResolvedValue(undefined),
    ...over,
  };
}

const password = () => screen.getByLabelText("Current password");

beforeEach(() => {
  toasts.clear();
  vi.mocked(leaveTo).mockClear();
});

describe("SsoDialog", () => {
  it("connects with the current password and opens the provider", async () => {
    const sso = api(account());
    render(<SsoDialog onClose={() => {}} api={sso} />);
    fireEvent.click(await screen.findByRole("button", { name: "Connect to Example ID" }));
    expect(screen.getByText("Enter your current password.")).toBeTruthy();
    expect(sso.connect).not.toHaveBeenCalled();
    fireEvent.change(password(), { target: { value: "secret passphrase" } });
    fireEvent.click(screen.getByRole("button", { name: "Connect to Example ID" }));
    await waitFor(() => expect(leaveTo).toHaveBeenCalledWith("https://idp.example.org/authorize"));
    expect(sso.connect).toHaveBeenCalledWith("secret passphrase");
  });

  it("disconnects and says so when the password is wrong", async () => {
    const disconnect = vi
      .fn()
      .mockRejectedValueOnce(new HttpError(401, "invalid_credentials", "no"))
      .mockResolvedValue(undefined);
    const sso = api(account({ identities: [IDENTITY] }), { disconnect });
    render(<SsoDialog onClose={() => {}} api={sso} />);
    const button = await screen.findByRole("button", { name: "Disconnect" });
    fireEvent.change(password(), { target: { value: "wrong" } });
    fireEvent.click(button);
    expect(await screen.findByText("The current password is not correct.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Disconnect" }));
    await waitFor(() => expect(sso.get).toHaveBeenCalledTimes(2));
    expect(disconnect).toHaveBeenCalledTimes(2);
  });

  it.each([
    [account({ identities: [IDENTITY], localLogin: false }), /lock you out/],
    [account({ identities: [IDENTITY], hasPassword: false }), /has no password/],
  ])("offers no action that would lock the person out", async (data, text) => {
    render(<SsoDialog onClose={() => {}} api={api(data)} />);
    expect(await screen.findByText(text)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Disconnect" })).toBeNull();
    expect(screen.queryByLabelText("Current password")).toBeNull();
  });
});

describe("takeSsoResult", () => {
  it("reads the outcome once and leaves the rest of the address", () => {
    window.history.replaceState(null, "", "/?device=dev1&oidc_linked=1");
    expect(takeSsoResult()).toEqual({ linked: true, error: null });
    expect(window.location.search).toBe("?device=dev1");
    expect(takeSsoResult()).toBeNull();
    window.history.replaceState(null, "", "/?oidc_error=identity_in_use");
    expect(takeSsoResult()).toEqual({ linked: false, error: "identity_in_use" });
    expect(window.location.search).toBe("");
  });
});
