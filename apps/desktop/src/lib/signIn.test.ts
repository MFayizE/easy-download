import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const apiMock = vi.hoisted(() => ({ vaultSetSecret: vi.fn() }));
vi.mock("./ipc", () => ({ api: apiMock }));

import SignInDialog from "./components/dialogs/SignInDialog.svelte";
import { loginSite } from "./rowState";
import type { DownloadRow } from "./types";

const row = (id: string, site: string, over: Partial<DownloadRow> = {}) =>
  ({
    id,
    state: "Failed",
    url: `${site}/${id}.zip`,
    errorCode: "UNAUTHORIZED",
    errorMessage: `${site} asks for a name and a password, or does not accept the ones it got`,
    ...over,
  }) as DownloadRow;

const SITE = "https://files.example";
const onSignedIn = vi.fn();
const onClose = vi.fn();
const show = (rows: DownloadRow[]) => render(SignInDialog, { rows, onSignedIn, onClose });
const type = (label: string, value: string) =>
  fireEvent.input(screen.getByLabelText(label), { target: { value } });
const submit = () => fireEvent.click(screen.getByRole("button", { name: "Sign in" }));

beforeEach(() => apiMock.vaultSetSecret.mockResolvedValue(undefined));
afterEach(() => {
  cleanup();
  vi.resetAllMocks();
});

describe("signing in to a site", () => {
  it("is offered for a download that failed without a login", () => {
    expect(loginSite(row("a", SITE))).toBe(SITE);
    expect(loginSite(row("a", SITE, { state: "Paused" }))).toBeUndefined();
    expect(loginSite(row("a", SITE, { errorCode: "INTERNAL_ERROR" }))).toBeUndefined();
    expect(loginSite(row("a", SITE, { errorMessage: "HTTP 403" }))).toBeUndefined();
  });

  it("stores the login for this site and goes on with its downloads", async () => {
    show([row("a", SITE), row("b", "https://other.example"), row("c", SITE)]);
    expect(screen.queryByText(/no encryption/)).toBeNull();
    await type("Name", "me");
    await type("Password", "secret: word ");
    await submit();
    await waitFor(() => expect(onClose).toHaveBeenCalled());
    const login = { kind: "site_login", label: SITE, secret: "me:secret: word " };
    expect(apiMock.vaultSetSecret.mock.calls).toEqual([[login]]);
    expect(onSignedIn).toHaveBeenCalledWith(["a", "c"]);
  });

  it("says what is wrong and forgets the password", async () => {
    show([row("a", "http://nas:5000")]);
    screen.getByText(/no encryption/);
    await type("Name", "a:b");
    await submit();
    expect((await screen.findByRole("alert")).textContent).toMatch(/colon/);
    expect(apiMock.vaultSetSecret).not.toHaveBeenCalled();

    apiMock.vaultSetSecret.mockRejectedValue({ kind: "Api", message: "no vault" });
    await type("Name", "me");
    await type("Password", "secret");
    await submit();
    await waitFor(() => expect(screen.getByRole("alert").textContent).toMatch(/no vault/));
    expect(screen.getByLabelText<HTMLInputElement>("Password").value).toBe("");
    expect(onSignedIn).not.toHaveBeenCalled();
    expect(onClose).not.toHaveBeenCalled();
  });
});
