import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/svelte";
import { afterEach, describe, expect, it, vi } from "vitest";
import InspectorDrawer from "./components/InspectorDrawer.svelte";
import SigningKeysTab from "./components/SigningKeysTab.svelte";
import { api } from "./ipc";
import type { DownloadDetailView, DownloadRow, SignatureStatus, SigningKey } from "./types";

const key: SigningKey = {
  id: "E7620F1842B4E81F",
  name: "Publisher",
  publicKey: "RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3",
  createdAt: 1,
};

const row: DownloadRow = {
  id: "0190a3f2-7b1c-7d2e-9a4b-1c2d3e4f5a6b",
  state: "Completed",
  url: "https://example.com/data.zip",
  filename: "data.zip",
  destDir: "D:/Downloads",
  totalBytes: 1000,
  downloadedBytes: 1000,
  category: "Archives",
  filePresence: "Present",
  errorCode: null,
  createdAt: 1,
  updatedAt: 2,
  completedAt: 2,
};

const detail = (extra: Partial<DownloadDetailView>, state = row.state): DownloadDetailView => ({
  summary: { ...row, state },
  finalPath: "D:/Downloads/data.zip",
  finalUrl: null,
  referrerUrl: null,
  sourceTitle: null,
  acceptRanges: true,
  etag: null,
  lastModified: null,
  contentType: null,
  computedBlake3: null,
  computedSha256: null,
  expectedChecksumAlgo: null,
  expectedChecksumHex: null,
  tags: [],
  notes: "",
  errorMessage: null,
  protocol: null,
  motwMechanism: null,
  segments: [],
  ...extra,
});

function inspect(extra: Partial<DownloadDetailView>, state = row.state) {
  const props = {
    open: true,
    dock: "bottom" as const,
    heightPx: 300,
    row: { ...row, state },
    detail: detail(extra, state),
    liveSegments: null,
    logs: [],
    onClose: vi.fn(),
    onHeightChange: vi.fn(),
    onDockToggle: vi.fn(),
    onPause: vi.fn(),
    onResume: vi.fn(),
    onRestartFromZero: vi.fn(),
    onCancel: vi.fn(),
    onOpenFile: vi.fn(),
    onRevealInFolder: vi.fn(),
    onVerify: vi.fn().mockResolvedValue(null),
    onOpenRefresh: vi.fn(),
    onOpenRelink: vi.fn(),
    onDelete: vi.fn(),
    onCopy: vi.fn(),
    onExtract: vi.fn(),
    onExportReceipt: vi.fn(),
  };
  render(InspectorDrawer, props);
  return props;
}

const signature = (status: SignatureStatus) => ({
  status,
  keyId: key.id,
  keyName: status === "verified" ? key.name : null,
  trustedComment: null,
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("signing keys", () => {
  it("approves a key only when the user asks, and shows a refusal", async () => {
    vi.spyOn(api, "listSigningKeys").mockResolvedValue([key]);
    const add = vi
      .spyOn(api, "addSigningKey")
      .mockRejectedValueOnce({ message: "this is not a minisign public key" })
      .mockResolvedValueOnce(key);
    render(SigningKeysTab);
    await screen.findByText(key.id);
    expect(add).not.toHaveBeenCalled();

    await fireEvent.input(screen.getByLabelText(/Name/), { target: { value: " Publisher " } });
    const text = screen.getByLabelText(/public key/);
    await fireEvent.input(text, { target: { value: ` ${key.publicKey}\n` } });
    await fireEvent.click(screen.getByRole("button", { name: "Approve key" }));
    expect((await screen.findByRole("alert")).textContent).toContain("not a minisign");
    await fireEvent.click(screen.getByRole("button", { name: "Approve key" }));
    await screen.findByText(`Approved Publisher (${key.id}).`);
    expect(add).toHaveBeenLastCalledWith({ name: "Publisher", publicKey: key.publicKey });
  });

  it("removes the chosen key", async () => {
    vi.spyOn(api, "listSigningKeys").mockResolvedValue([key]);
    const remove = vi.spyOn(api, "deleteSigningKey").mockResolvedValue();
    render(SigningKeysTab);
    await fireEvent.click(await screen.findByRole("button", { name: "Remove Publisher" }));
    await waitFor(() => expect(remove).toHaveBeenCalledWith(key.id));
  });
});

describe("trust in the inspector", () => {
  it("never calls an unknown signature verified", () => {
    inspect({ signature: signature("not_verified") });
    expect(
      screen.getByText(`Present, not verified: key ${key.id} is not approved`),
    ).toBeTruthy();
    cleanup();
    inspect({ signature: signature("verified") });
    expect(
      screen.getByText(`Verified with the approved key Publisher (${key.id})`),
    ).toBeTruthy();
  });

  it("offers no way to use a file whose signature failed, but lets it be checked again", async () => {
    const props = inspect({ signature: signature("failed") }, "Failed");
    expect(screen.getByText(/^Failed: the file or its signature was changed/)).toBeTruthy();
    for (const name of ["Open", "Extract", "Export receipt…"]) {
      expect(screen.queryByRole("button", { name })).toBeNull();
    }
    await fireEvent.click(screen.getByRole("button", { name: "Verify" }));
    await fireEvent.click(screen.getByRole("checkbox", { name: "Check the signature" }));
    await fireEvent.click(screen.getByRole("button", { name: "Run check" }));
    expect(props.onVerify).toHaveBeenCalledWith(row.id, "blake3", undefined, true);
  });

  it("shows why the steps after a download stopped", () => {
    inspect({ postprocStatus: "blocked", postprocMessage: "the virus scanner objects" });
    expect(screen.getByText("Stopped by a check: the virus scanner objects")).toBeTruthy();
  });

  it("exports a receipt on request and says what it does not prove", async () => {
    const props = inspect({});
    expect(
      screen.getByText(
        "Signed by this installation — detects later changes; does not prove origin to third parties",
      ),
    ).toBeTruthy();
    expect(props.onExportReceipt).not.toHaveBeenCalled();
    await fireEvent.click(screen.getByRole("button", { name: "Export receipt…" }));
    expect(props.onExportReceipt).toHaveBeenCalledWith(row.id);
  });
});
