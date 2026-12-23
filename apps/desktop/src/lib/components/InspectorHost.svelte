<script lang="ts">
  import type { Deck } from "../deck.svelte";
  import type { Inspector } from "../inspector.svelte";
  import { api } from "../ipc";
  import type { Notices } from "../notices.svelte";
  import type { Preferences } from "../preferences.svelte";
  import type { ChecksumAlgo, DownloadRow } from "../types";
  import InspectorDrawer from "./InspectorDrawer.svelte";
  import type { SettingsTab } from "./SettingsModal.svelte";

  let {
    deck,
    inspector,
    prefs,
    notices,
    dock,
    onClose,
    onOpenRefresh,
    onOpenRelink,
    onOpenHandoff,
    onOpenSettings,
    onDelete,
  }: {
    deck: Deck;
    inspector: Inspector;
    prefs: Preferences;
    notices: Notices;
    dock: "bottom" | "right";
    onClose: () => void;
    onOpenRefresh: (row: DownloadRow) => void;
    onOpenRelink: (row: DownloadRow) => void;
    onOpenHandoff: (row: DownloadRow) => void;
    onOpenSettings: (tab: SettingsTab) => void;
    onDelete: (ids: string[], deleteFile: boolean) => void;
  } = $props();

  async function verify(
    id: string,
    algo?: ChecksumAlgo,
    expectedHex?: string,
    checkSignature?: boolean,
  ) {
    const result = await notices.attempt(
      api.verifyDownload({
        id,
        ...(algo && { algo }),
        ...(expectedHex && { expectedHex }),
        ...(checkSignature && { checkSignature }),
      }),
      "The verification failed.",
    );
    if (checkSignature && result) void inspector.reload(id);
    return result;
  }

  async function extract(id: string) {
    const done = await notices.attempt(api.extractDownload({ id }), "Extraction failed.");
    if (done) notices.show(`Extracted ${done.files_extracted} file(s).`, "ok");
  }

  async function exportReceipt(id: string) {
    const written = await notices.attempt(api.exportReceipt(id), "Could not export the receipt.");
    if (written) notices.show("Receipt written.", "ok");
  }
</script>

<InspectorDrawer
  open={prefs.drawerOpen}
  {dock}
  heightPx={prefs.drawerHeight}
  row={(inspector.id && deck.rowMap.get(inspector.id)) || null}
  detail={inspector.detail}
  liveSegments={inspector.segments}
  logs={(inspector.id && deck.logs.get(inspector.id)) || []}
  loadPeers={api.getDownloadPeers}
  loadDiagnostics={api.getDownloadDiagnostics}
  onHeightChange={(drawerHeight) => prefs.update({ drawerHeight })}
  onDockToggle={() =>
    prefs.update({ drawerDock: prefs.drawerDock === "bottom" ? "right" : "bottom" })}
  onPause={(row) => void deck.togglePause(row)}
  onResume={(row) => void deck.togglePause(row)}
  onRestartFromZero={(row) =>
    void notices.attempt(deck.restartFromZero(row.id), "Could not start the download again.")}
  onCancel={(row) => void deck.cancel([row.id])}
  onOpenFile={(id) => void notices.attempt(api.openFile(id), "Could not open the file.")}
  onRevealInFolder={(id) =>
    void notices.attempt(api.revealInFolder(id), "Could not show the file in its folder.")}
  onPreviewMedia={(id) => void notices.attempt(api.previewMedia(id), "Preview failed.")}
  onCopy={(text, label) => void notices.copy(text, `Copied ${label}`)}
  onVerify={verify}
  onExtract={(id) => void extract(id)}
  onExportReceipt={(id) => void exportReceipt(id)}
  {onClose}
  {onOpenRefresh}
  {onOpenRelink}
  {onOpenHandoff}
  {onOpenSettings}
  {onDelete}
/>
