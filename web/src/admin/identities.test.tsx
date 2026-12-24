import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { toasts } from "../ui";
import { DEFAULT_OIDC_SETTINGS, type AdminApi, type OidcView, type User } from "./api";
import { OidcSection } from "./OidcSection";
import { UsersSection } from "./UsersSection";

const user = (id: number, username: string, over: Partial<User> = {}): User => ({
  id,
  username,
  role: "operator",
  disabled: false,
  mustChangePassword: false,
  createdAtMs: 0,
  lastLoginMs: null,
  sessions: 0,
  email: null,
  oidc: false,
  identities: [],
  ...over,
});

const IDENTITY = {
  id: 7,
  issuer: "https://idp.example.org",
  subject: "sub-old",
  email: null,
  linkedAtMs: 1_700_000_000_000,
  lastLoginMs: null,
};

const VIEW: OidcView = {
  settings: { ...DEFAULT_OIDC_SETTINGS },
  source: "database",
  redirectUrl: null,
  postLogoutUrl: null,
  backchannelUrl: null,
  clientSecretSet: false,
  oidcAdminExists: false,
  localLoginActive: true,
  keepLocalLogin: false,
  lastError: null,
  lastRefusal: {
    at: 1_700_000_000,
    code: "no_account",
    message: "No account matched.",
    claims: [],
    id: "refusal-1",
    identity: {
      issuer: "https://idp.example.org",
      subject: "sub-anna",
      name: "Anna Example",
      email: null,
      emailVerified: false,
    },
  },
  discovery: null,
  normalizedFrom: null,
};

const USERS = [
  user(1, "anna"),
  user(2, "bert", { oidc: true, identities: [IDENTITY] }),
  user(3, "carl", { disabled: true }),
];

beforeEach(() => toasts.clear());

describe("linking a refused sign-in", () => {
  it("offers only enabled accounts without an identity and names the refusal by id", async () => {
    const api = {
      getOidc: vi.fn().mockResolvedValue(VIEW),
      listUsers: vi.fn().mockResolvedValue(USERS),
      linkRefusal: vi.fn().mockResolvedValue(undefined),
    } as unknown as AdminApi;
    render(<OidcSection api={api} />);
    fireEvent.click(await screen.findByRole("button", { name: "Link to account" }));
    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getByText("Anna Example")).toBeTruthy();
    expect(within(dialog).getByText("sub-anna")).toBeTruthy();
    expect(within(dialog).getByText(/Link only if you know/)).toBeTruthy();
    const select = await within(dialog).findByRole("combobox", { name: "Account" });
    expect(within(select).queryByRole("option", { name: /bert|carl/ })).toBeNull();
    fireEvent.change(select, { target: { value: "1" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Link to anna" }));
    await waitFor(() => expect(api.linkRefusal).toHaveBeenCalledWith("refusal-1", 1));
  });
});

describe("unlinking in the user list", () => {
  it("shows the identity and unlinks it after a confirmation", async () => {
    const api = {
      listUsers: vi.fn().mockResolvedValue(USERS),
      listInvites: vi.fn().mockResolvedValue([]),
      unlinkIdentity: vi.fn().mockResolvedValue(undefined),
    } as unknown as AdminApi;
    render(<UsersSection api={api} selfId={1} />);
    fireEvent.click(await screen.findByRole("button", { name: "Actions for bert" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Single sign-on…" }));
    expect(screen.getByText("sub-old")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Unlink" }));
    expect(api.unlinkIdentity).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Unlink identity" }));
    await waitFor(() => expect(api.unlinkIdentity).toHaveBeenCalledWith(2, 7));
  });
});

describe("resetting a password", () => {
  it("says that single sign-on stays and disconnects it only when asked", async () => {
    const api = {
      listUsers: vi.fn().mockResolvedValue(USERS),
      listInvites: vi.fn().mockResolvedValue([]),
      resetPassword: vi.fn().mockResolvedValue(null),
    } as unknown as AdminApi;
    render(<UsersSection api={api} selfId={1} />);
    const open = async (name: string) => {
      fireEvent.click(await screen.findByRole("button", { name: `Actions for ${name}` }));
      fireEvent.click(screen.getByRole("menuitem", { name: "Reset password…" }));
      return screen.getByRole("dialog");
    };
    let dialog = await open("anna");
    expect(within(dialog).queryByRole("switch")).toBeNull();
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));

    dialog = await open("bert");
    expect(within(dialog).getByText(/connected to single sign-on/)).toBeTruthy();
    fireEvent.click(within(dialog).getByRole("switch", { name: "Also disconnect single sign-on" }));
    fireEvent.click(within(dialog).getByRole("button", { name: "Reset password" }));
    await waitFor(() => expect(api.resetPassword).toHaveBeenCalledWith(2, undefined, true));
  });
});
