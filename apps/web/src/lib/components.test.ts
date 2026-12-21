import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import Login from "./Login.svelte";
import PeersPanel from "./PeersPanel.svelte";
import { api } from "./api";
import { ApiError } from "./api";

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("Login", () => {
  it("signs in with the key, clears the field and reports the scope", async () => {
    const login = vi.spyOn(api, "login").mockResolvedValue({ scope: "control" });
    const onSignedIn = vi.fn();
    render(Login, { onSignedIn });
    const input = screen.getByLabelText("API key") as HTMLInputElement;
    expect(input.type).toBe("password");
    await fireEvent.input(input, { target: { value: "ezdl_aaaaaaaa_secret" } });
    await fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
    await waitFor(() => expect(onSignedIn).toHaveBeenCalledWith("control"));
    expect(login).toHaveBeenCalledWith("ezdl_aaaaaaaa_secret");
    expect(input.value).toBe("");
  });

  it("shows the lockout guidance on 429 and the plaintext-listener guidance on 403", async () => {
    const login = vi.spyOn(api, "login").mockRejectedValueOnce(new ApiError(429, "UNAUTHORIZED", "x", 30));
    render(Login, { onSignedIn: vi.fn() });
    await fireEvent.input(screen.getByLabelText("API key"), { target: { value: "k" } });
    await fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
    expect((await screen.findByRole("alert")).textContent).toContain("about 30 seconds");
    login.mockRejectedValueOnce(new ApiError(403, "UNAUTHORIZED", "cookie_login_disabled"));
    await fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
    await waitFor(() => expect(screen.getByRole("alert").textContent).toContain("without TLS"));
  });

  it("never renders the typed key in the page", async () => {
    vi.spyOn(api, "login").mockRejectedValue(new ApiError(401, "UNAUTHORIZED", "authentication required"));
    render(Login, { onSignedIn: vi.fn() });
    await fireEvent.input(screen.getByLabelText("API key"), { target: { value: "ezdl_SENTINEL_key" } });
    await fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
    await screen.findByRole("alert");
    expect(document.body.innerText ?? document.body.textContent).not.toContain("ezdl_SENTINEL_key");
  });
});

describe("PeersPanel (remote view)", () => {
  it("shows counts and web-seed hosts and states that addresses are redacted", async () => {
    vi.spyOn(api, "peers").mockResolvedValue({
      id: "x",
      is_torrent: true,
      peer_count: 7,
      peers: [],
      peers_redacted: true,
      bytes_from_peers: 2048,
      bytes_from_webseeds: 1024,
      webseeds: [{ host: "mirror.example.org", bytes_downloaded: 1024, evicted: false }],
    });
    render(PeersPanel, { id: "x" });
    expect(await screen.findByText(/mirror\.example\.org/)).toBeTruthy();
    expect(screen.getByText(/Peer addresses are only visible to local clients/)).toBeTruthy();
    expect(screen.queryByLabelText("Peer addresses")).toBeNull();
  });

  it("says so for non-torrent downloads", async () => {
    vi.spyOn(api, "peers").mockResolvedValue({ id: "x", is_torrent: false, peer_count: 0, peers: [], peers_redacted: false, bytes_from_peers: 0, bytes_from_webseeds: 0, webseeds: [] });
    render(PeersPanel, { id: "x" });
    expect(await screen.findByText(/only shown for BitTorrent/)).toBeTruthy();
  });
});
