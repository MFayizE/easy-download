import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/svelte";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import SettingsModal from "./components/settings/SettingsModal.svelte";
import { BrowserLinks } from "./browserLinks.svelte";
import { Helpers } from "./helpers.svelte";
import { NewVersion } from "./newVersion.svelte";
import { api } from "./ipc";
import { Preferences } from "./preferences.svelte";
import { anchor, SECTIONS, searchSettings, sectionOf, type SettingsTarget } from "./settingsIndex";
import type { NativeHostStatusRowView, PostProcSettingsView, ReceiptCheckView, SettingsViewDto } from "./types";

const settings: SettingsViewDto = {
  defaultDestDir: "D:/Downloads",
  overflowDir: null,
  maxConcurrentDownloads: 4,
  defaultMaxConnsPerDownload: 8,
  writeBufferMb: 16,
  globalMaxBps: null,
  http3Mode: "auto",
  overwriteExisting: false,
  sqliteSynchronousFull: false,
  pauseOnMetered: false,
  keepAwake: true,
};

const postproc = (): PostProcSettingsView => ({
  settings: {
    sibling_checksum_autofetch: true,
    auto_extract: false,
    delete_archive_after_extract: false,
    av: { enabled: true, engine: "defender", executable: null },
    virustotal_enabled: false,
    hook: { enabled: false, executable: "", args_template: ["{file}"], timeout_secs: 60 },
    webhooks: [{ name: "chat", enabled: true, template: "discord" }],
  },
  vault_configured: {
    virustotal_api_key: false,
    webhooks: ["chat"],
    archive_passwords: [],
    s3_access_key: false,
    s3_secret_key: false,
    hf_token: true,
    github_token: false,
    ssh_private_key: false,
    ssh_passphrase: false,
    sftp_password: false,
    ftp_password: false,
    proxy_password: false,
    site_logins: ["https://files.example"],
    memory_only: false,
  },
});

const button = (name: string | RegExp) => screen.getByRole("button", { name });

beforeEach(() => {
  let saved = postproc();
  const answers = {
    getSettings: settings,
    listRules: [],
    getSchedule: {
      enabled: false,
      slots: Array.from({ length: 168 }, () => ({ mode: "unlimited" })),
      adaptive: {
        enabled: false,
        spikeThresholdMs: 50,
        minFloorBps: 262_144,
        detectFullscreen: false,
      },
    },
    getNetworkSettings: {
      dns_mode: "system",
      vpn_kill_switch: true,
    },
    listNetworkInterfaces: [],
    listSidecars: [],
    nativeHostStatus: [],
    listSigningKeys: [],
    listRemotes: [],
    getStartWithComputer: { available: true, on: false },
    getAppInfo: {
      desktopVersion: "1.2.3",
      daemonVersion: "1.2.2",
      os: "windows",
      arch: "x86_64",
      portable: false,
    },
  };
  for (const [name, answer] of Object.entries(answers)) {
    vi.spyOn(api, name as "getSettings").mockResolvedValue(answer as never);
  }
  vi.spyOn(api, "getPostprocSettings").mockImplementation(async () => structuredClone(saved));
  vi.spyOn(api, "updatePostprocSettings").mockImplementation(async (next) => {
    saved = { ...saved, settings: structuredClone(next) };
    return structuredClone(saved);
  });
  vi.spyOn(api, "vaultSetSecret").mockResolvedValue(undefined);
  vi.spyOn(api, "vaultDeleteSecret").mockResolvedValue(undefined);
  vi.spyOn(api, "updateUiPreferences").mockResolvedValue(undefined as never);
  vi.spyOn(api, "updateSettings").mockImplementation(async (patch) => ({ ...settings, ...patch }));
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

async function open(target: SettingsTarget) {
  const prefs = new Preferences();
  const props = {
    target,
    prefs,
    links: new BrowserLinks(),
    helpers: new Helpers(prefs),
    newVersion: new NewVersion(),
    portable: null,
    powerAction: "none" as const,
    onPowerAction: vi.fn(),
    onChanged: vi.fn(),
    onOpenShortcuts: vi.fn(),
    onClose: vi.fn(),
  };
  const view = render(SettingsModal, { props });
  await waitFor(() => expect(api.getSettings).toHaveBeenCalled());
  return { props, ...view };
}

describe("settings", () => {
  it("has exactly seven sections", async () => {
    await open("general");
    const nav = within(screen.getByRole("navigation", { name: "Settings sections" }));
    expect(nav.getAllByRole("button").map((b) => b.textContent?.trim())).toEqual([
      "General",
      "Speed and network",
      "Rules and automation",
      "Browser and video",
      "Security",
      "Other computers",
      "About",
    ]);
  });

  it.each(SECTIONS.flatMap((s) => s.items.map((item) => [s.label, item.id, item.label] as const)))(
    "%s: the search leads to “%s” (%s)",
    async (section, id) => {
      await open(id);
      const place = await waitFor(() => {
        const found = document.getElementById(anchor(id));
        expect(found?.hasAttribute("data-found")).toBe(true);
        return found as HTMLElement;
      });
      expect(place.closest("section[aria-label]")?.getAttribute("aria-label")).toBe(section);
      const closed = [...document.querySelectorAll("details:not([open])")];
      expect(closed.some((d) => d.contains(place))).toBe(false);
    },
  );

  it("starts with the computer only when the system says so", async () => {
    const set = vi.spyOn(api, "setStartWithComputer");
    set.mockRejectedValueOnce({ message: "The system did not take the change." });
    set.mockResolvedValueOnce({ available: true, on: true });
    await open("general");
    const box = await screen.findByRole<HTMLInputElement>("switch", { name: "Start with the computer" });
    await waitFor(() => expect(box.disabled).toBe(false));
    await fireEvent.click(box);
    expect((await screen.findByRole("alert")).textContent).toContain("did not take the change");
    expect(box.checked).toBe(false);
    await fireEvent.click(box);
    await waitFor(() => expect(box.checked).toBe(true));
    expect(set.mock.calls).toEqual([[true], [true]]);
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("does not offer it in the portable version", async () => {
    vi.mocked(api.getStartWithComputer).mockResolvedValue({ available: false, on: false });
    await open("general");
    await screen.findByText(/Not in the portable version/);
    const box = screen.getByRole<HTMLInputElement>("switch", { name: "Start with the computer" });
    expect(box.disabled).toBe(true);
  });

  it("finds a setting by other words and keeps expert settings closed until then", async () => {
    await open("network");
    const buffer = await screen.findByLabelText(/Write buffer/);
    expect(buffer.closest("details")?.open).toBe(false);
    const search = screen.getByRole("searchbox", { name: "Search settings" });
    await fireEvent.input(search, { target: { value: "power loss" } });
    expect(screen.getByRole("status").textContent).toBe("1 found");
    await fireEvent.keyDown(search, { key: "Enter" });
    const sqlite = await screen.findByRole("checkbox", { name: /synchronous=FULL/ });
    await waitFor(() => expect(document.activeElement).toBe(sqlite));
    expect(sqlite.closest("details")?.open).toBe(true);
  });

  it("searches in every section", () => {
    expect(searchSettings("  ")).toEqual([]);
    expect(searchSettings("zebra")).toEqual([]);
    expect(searchSettings("tofu").map((m) => m.id)).toEqual(["host-keys"]);
    expect(searchSettings("argv").map((m) => m.id)).toEqual(["hook"]);
    expect(searchSettings("VPN kill").map((m) => m.id)).toEqual(["interface"]);
    expect(searchSettings("queue")[0]?.id).toBe("queues");
    expect(sectionOf("host-keys")).toBe("security");
  });

  it("clears the search with Escape before it closes", async () => {
    const { props } = await open("general");
    const search = screen.getByRole<HTMLInputElement>("searchbox", { name: "Search settings" });
    await fireEvent.input(search, { target: { value: "dns" } });
    await fireEvent.keyDown(search, { key: "Escape" });
    expect(search.value).toBe("");
    expect(props.onClose).not.toHaveBeenCalled();
    await fireEvent.keyDown(search, { key: "Escape" });
    expect(props.onClose).toHaveBeenCalled();
  });

  it("sends only what was changed, so an older daemon gets no unknown field", async () => {
    const { props } = await open("network");
    const box = await screen.findByRole<HTMLInputElement>("checkbox", {
      name: /metered connections/,
    });
    expect(box.checked).toBe(false);
    expect(screen.queryByRole("button", { name: "Save settings" })).toBeNull();
    await fireEvent.click(box);
    await fireEvent.click(screen.getByRole("checkbox", { name: /computer awake/ }));
    await fireEvent.input(screen.getByLabelText(/^Speed limit/), { target: { value: "2.5" } });
    await fireEvent.click(button("Save settings"));
    await screen.findByText("Settings saved.");
    expect(api.updateSettings).toHaveBeenCalledWith({
      pauseOnMetered: true,
      keepAwake: false,
      globalMaxBps: 2_500_000,
    });
    expect(props.onChanged).toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: "Save settings" })).toBeNull();
  });

  it("keeps what was typed when another section is looked at", async () => {
    await open("general");
    const folder = await screen.findByLabelText<HTMLInputElement>("Default folder");
    await fireEvent.input(folder, { target: { value: "E:/New" } });
    await fireEvent.click(button("About"));
    expect(await screen.findByText("1.2.3")).toBeTruthy();
    expect(screen.getByText("1.2.2")).toBeTruthy();
    await fireEvent.click(button("General"));
    expect(screen.getByLabelText<HTMLInputElement>("Default folder").value).toBe("E:/New");
  });

  it("offers no network form when the settings cannot be read", async () => {
    vi.spyOn(api, "getNetworkSettings").mockRejectedValue({ message: "no daemon" });
    await open("network");
    expect((await screen.findByRole("alert")).textContent).toBe("no daemon");
    expect(screen.queryByRole("button", { name: "Save network settings" })).toBeNull();
  });

  it("does not undo the virus checks when a switch of the automation is used", async () => {
    await open("routing");
    const extract = await screen.findByRole("switch", { name: /^Extract all archives/ });
    const now = postproc().settings;
    vi.spyOn(api, "getPostprocSettings").mockResolvedValue({
      ...postproc(),
      settings: { ...now, virustotal_enabled: true },
    });
    await fireEvent.click(extract);
    await waitFor(() =>
      expect(api.updatePostprocSettings).toHaveBeenCalledWith({
        ...now,
        auto_extract: true,
        virustotal_enabled: true,
      }),
    );
  });

  it("removes a webhook and its secret address", async () => {
    await open("webhooks");
    await fireEvent.click(await screen.findByRole("button", { name: "Remove chat" }));
    await screen.findByText("Removed chat.");
    expect(vi.mocked(api.updatePostprocSettings).mock.calls[0]?.[0].webhooks).toEqual([]);
    expect(api.vaultDeleteSecret).toHaveBeenCalledWith({ kind: "webhook", label: "chat" });
  });

  it("offers all eight protocol secrets and shows none of them", async () => {
    await open("credentials");
    const vault = document.getElementById(anchor("credentials")) as HTMLElement;
    await within(vault).findByText("Saved");
    const fields = [...vault.querySelectorAll("input")];
    expect(fields).toHaveLength(8);
    expect(fields.every((f) => f.type === "password" && f.value === "")).toBe(true);
    const token = within(vault).getByLabelText<HTMLInputElement>("GitHub token");
    await fireEvent.input(token, { target: { value: " t0ken " } });
    vi.mocked(api.vaultSetSecret).mockRejectedValueOnce({ message: "locked" });
    await fireEvent.click(button("Save: GitHub token"));
    await within(vault).findByText("locked");
    expect(api.vaultSetSecret).toHaveBeenCalledWith({ kind: "github_token", secret: "t0ken" });
    expect(token.value).toBe("");
  });

  const valid: ReceiptCheckView = {
    cancelled: false,
    valid: true,
    problem: null,
    signerFingerprint: "ab",
    fileMatches: true,
    contents: {
      filename: "a.iso",
      sourceUrl: "https://example.com/a.iso",
      totalBytes: 1024,
      blake3: "ab".repeat(32),
      sha256: null,
      issuedAt: 1,
      completedAt: null,
      signatureStatus: "not_verified",
    },
  };

  it("verifies a receipt without sending a path, and never calls a bad one valid", async () => {
    const check = vi.spyOn(api, "verifyReceiptFile").mockResolvedValue(valid);
    await open("receipt");
    await fireEvent.click(button("Verify receipt…"));
    expect(await screen.findByText("Valid")).toBeTruthy();
    expect(screen.getByText("https://example.com/a.iso")).toBeTruthy();
    expect(check).toHaveBeenCalledWith(true);

    // The user closes the file dialog: the last result stays.
    check.mockResolvedValue({ ...valid, cancelled: true, valid: false, contents: null });
    await fireEvent.click(button("Verify receipt…"));
    expect(screen.getByText("Valid")).toBeTruthy();

    check.mockResolvedValue({
      ...valid,
      valid: false,
      problem: { code: "signature", message: "The receipt was changed." },
    });
    await fireEvent.click(button("Verify receipt…"));
    expect(await screen.findByText("Not valid")).toBeTruthy();
    expect(screen.getByText("The receipt was changed.")).toBeTruthy();
    expect(screen.queryByText("https://example.com/a.iso")).toBeNull();
  });

  it("explains a receipt of another installation without words of the command line", async () => {
    vi.spyOn(api, "verifyReceiptFile").mockResolvedValue({
      ...valid,
      valid: false,
      problem: {
        code: "unknown_signer",
        message: "another installation signed this receipt, not the one named with --signer",
      },
    });
    await open("receipt");
    await fireEvent.click(button("Verify receipt…"));
    const status = (await screen.findByText("Not valid")).closest('[role="status"]')!;
    expect(status.textContent).toContain("This receipt was signed by a different Downdeck installation.");
    expect(status.textContent).not.toContain("--signer");
    expect(screen.queryByText("https://example.com/a.iso")).toBeNull();
  });

  const browser = (id: string, over = {}): NativeHostStatusRowView => ({
    browser: id,
    state: "absent",
    detail: "",
    hostPath: null,
    mode: null,
    manifestPath: null,
    registryKey: null,
    onThisComputer: true,
    extension: "manual",
    lastContactMs: null,
    sharedWith: [],
    ...over,
  });

  it("connects a browser only after the plan was shown, and says that the extension is missing", async () => {
    const status = vi.spyOn(api, "nativeHostStatus").mockResolvedValue([browser("edge")]);
    vi.spyOn(api, "nativeHostInstallPlan").mockResolvedValue({
      actions: ["Write the registry key"],
      skippedForeign: [],
    } as never);
    const install = vi.spyOn(api, "nativeHostInstall").mockResolvedValue({} as never);
    await open("extension");
    await fireEvent.click(await screen.findByRole("button", { name: "Connect…" }));
    expect(await screen.findByText("Write the registry key")).toBeTruthy();
    expect(install).not.toHaveBeenCalled();
    status.mockResolvedValue([browser("edge", { state: "installed" })]);
    await fireEvent.click(button("Connect"));
    await screen.findByText(/Downdeck is ready for Edge\. Now add the extension there/);
    expect(install).toHaveBeenCalledWith({ browsers: ["edge"], confirmed: true });
    expect(screen.getByText("Waiting for the extension")).toBeTruthy();
    expect(screen.queryByText("Connected")).toBeNull();

    // The guide opens by itself. It gets the folder without sending a path.
    const guide = await screen.findByRole("dialog", { name: "Add Downdeck to Edge" });
    expect(guide.textContent).toContain("edge://extensions");
    expect(guide.textContent).toContain("on the left side of the page");
    const folder = vi.spyOn(api, "openExtensionFolder").mockResolvedValue({ path: "C:\\data\\Downdeck extension" });
    await fireEvent.click(within(guide).getByRole("button", { name: "Show folder" }));
    await within(guide).findByText("C:\\data\\Downdeck extension");
    expect(folder).toHaveBeenCalledWith();

    status.mockResolvedValue([browser("edge", { state: "installed", lastContactMs: Date.now() })]);
    await within(guide).findByText(/Edge is connected/, {}, { timeout: 4000 });
    await fireEvent.click(within(guide).getByRole("button", { name: "Done" }));
    expect(await screen.findByText("Connected")).toBeTruthy();
    expect(screen.queryByRole("dialog", { name: "Add Downdeck to Edge" })).toBeNull();
  });

  it("opens the store when the extension has a page there", async () => {
    vi.spyOn(api, "nativeHostStatus").mockResolvedValue([
      browser("edge", { state: "installed", extension: "store" }),
    ]);
    const store = vi.spyOn(api, "openExtensionStore").mockResolvedValue(undefined);
    await open("extension");
    await fireEvent.click(await screen.findByRole("button", { name: "Add extension to Edge" }));
    expect(store).toHaveBeenCalledWith("edge");
    expect(screen.queryByRole("dialog", { name: "Add Downdeck to Edge" })).toBeNull();
  });

  it("disconnects browsers with one entry together, and only after a question", async () => {
    const installed = { state: "installed", lastContactMs: Date.now() };
    vi.spyOn(api, "nativeHostStatus").mockResolvedValue([
      browser("chrome", { ...installed, sharedWith: ["brave"] }),
      browser("brave", { ...installed, sharedWith: ["chrome"] }),
    ]);
    const uninstall = vi.spyOn(api, "nativeHostUninstall").mockResolvedValue({} as never);
    await open("extension");
    await fireEvent.click((await screen.findAllByRole("button", { name: "Disconnect" }))[0]!);
    expect(uninstall).not.toHaveBeenCalled();
    await fireEvent.click(button("Disconnect Chrome and Brave"));
    expect(uninstall).toHaveBeenCalledWith({ browsers: ["chrome", "brave"], confirmed: true });
  });

  it("does not offer a browser that has no extension yet, and puts missing browsers aside", async () => {
    vi.spyOn(api, "nativeHostStatus").mockResolvedValue([
      browser("chrome", { state: "installed", extension: "none", sharedWith: ["brave"] }),
      browser("brave", { state: "installed", onThisComputer: false, sharedWith: ["chrome"] }),
      browser("firefox", { state: "installed", onThisComputer: false }),
    ]);
    await open("extension");
    expect(await screen.findByText("Not available yet")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Connect…" })).toBeNull();
    expect(screen.getByText("Not found on this computer: Brave, Firefox")).toBeTruthy();
  });

  const update = {
    currentVersion: "0.1.0",
    latestVersion: "0.2.0" as string | null,
    updateAvailable: true,
    releasedAt: null,
    notes: null,
    sha256: null,
    sizeBytes: null,
    keyStatus: "release",
    message: "A verified update is available.",
  };

  it("offers the installer only after the update was downloaded", async () => {
    const none = { installed: "0.1.0", latest: "0.1.0", update_available: false, download_bytes: 0 };
    const look = vi.spyOn(api, "checkSidecarUpdate").mockRejectedValueOnce({ message: "offline" });
    const check = vi.spyOn(api, "checkForUpdates");
    const page = vi.spyOn(api, "openReleasePage").mockResolvedValue(undefined);
    vi.spyOn(api, "downloadUpdate").mockResolvedValue(undefined as never);
    const run = vi.spyOn(api, "openDownloadedUpdate").mockResolvedValue(undefined as never);
    await open("updates");
    await fireEvent.click(button("Check for updates"));
    expect((await screen.findByRole("alert")).textContent).toBe("offline");

    look.mockResolvedValueOnce(none);
    await fireEvent.click(button("Check for updates"));
    await screen.findByText("This is the newest version.");
    expect(check).not.toHaveBeenCalled();

    // Without the key in the build there is only the page.
    look.mockResolvedValue({ ...none, latest: "0.2.0", update_available: true });
    check.mockResolvedValueOnce({ ...update, updateAvailable: false, keyStatus: "unconfigured" } as never);
    await fireEvent.click(button("Check for updates"));
    await fireEvent.click(await screen.findByRole("button", { name: "What is new" }));
    expect(page).toHaveBeenCalledWith("0.2.0");
    await waitFor(() => expect(check).toHaveBeenCalledTimes(1));
    expect(screen.queryByRole("button", { name: "Download update" })).toBeNull();

    check.mockResolvedValueOnce(update as never);
    await fireEvent.click(button("Check for updates"));
    const download = await screen.findByRole("button", { name: "Download update" });
    expect(screen.queryByRole("button", { name: "Open installer" })).toBeNull();
    await fireEvent.click(download);
    await fireEvent.click(await screen.findByRole("button", { name: "Open installer" }));
    await waitFor(() => expect(run).toHaveBeenCalledTimes(1));
  });

  it("opens the list of shortcuts", async () => {
    const { props } = await open("about");
    await fireEvent.click(button(/^Show shortcuts/));
    expect(props.onOpenShortcuts).toHaveBeenCalled();
  });
});
