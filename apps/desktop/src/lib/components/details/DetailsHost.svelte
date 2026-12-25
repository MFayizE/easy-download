<script lang="ts">
  import type { Deck } from "../../deck.svelte";
  import type { Inspector } from "../../inspector.svelte";
  import { api } from "../../ipc";
  import type { Notices } from "../../notices.svelte";
  import type { Preferences } from "../../preferences.svelte";
  import type { RowActions } from "../../rowActions";
  import type { SettingsTarget } from "../../settingsIndex";
  import type { ChecksumAlgo } from "../../types";
  import DetailsPanel from "./DetailsPanel.svelte";

  let {
    deck,
    inspector,
    prefs,
    notices,
    dock,
    dockIsFree,
    open,
    actions,
    onClose,
    onOpenSettings,
  }: {
    deck: Deck;
    inspector: Inspector;
    prefs: Preferences;
    notices: Notices;
    dock: "bottom" | "right";
    /** The window has room for both sides, so the user can choose. */
    dockIsFree: boolean;
    open: boolean;
    actions: RowActions;
    onClose: () => void;
    onOpenSettings: (at: SettingsTarget) => void;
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

<DetailsPanel
  {open}
  {dock}
  heightPx={prefs.drawerHeight}
  row={(inspector.id && deck.rowMap.get(inspector.id)) || null}
  detail={inspector.detail}
  liveSegments={inspector.segments}
  logs={(inspector.id && deck.logs.get(inspector.id)) || []}
  loadPeers={api.getDownloadPeers}
  loadDiagnostics={api.getDownloadDiagnostics}
  onHeightChange={(drawerHeight) => prefs.update({ drawerHeight })}
  onDockToggle={dockIsFree
    ? () => prefs.update({ drawerDock: dock === "bottom" ? "right" : "bottom" })
    : undefined}
  onPause={actions.togglePause}
  onResume={actions.togglePause}
  onRestartFromZero={(row) =>
    void notices.attempt(deck.restartFromZero(row.id), "Could not start the download again.")}
  onCancel={(row) => actions.cancel([row.id])}
  onOpenFile={actions.open}
  onRevealInFolder={actions.reveal}
  onPreviewMedia={(id) => void notices.attempt(api.previewMedia(id), "Preview failed.")}
  onCopy={(text, label) => void notices.copy(text, `Copied ${label}`)}
  onVerify={verify}
  onExtract={(id) => void extract(id)}
  onExportReceipt={(id) => void exportReceipt(id)}
  {onClose}
  onOpenRefresh={actions.refresh}
  onOpenRelink={actions.relink}
  onOpenHandoff={(row) => actions.handOff([row])}
  onDelete={actions.remove}
  {onOpenSettings}
/>
