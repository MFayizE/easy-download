<script lang="ts">
  import type { Deck } from "../deck.svelte";
  import type { Inspector } from "../inspector.svelte";
  import { api } from "../ipc";
  import type { Notices } from "../notices.svelte";
  import type { Preferences } from "../preferences.svelte";
  import type { RowActions } from "../rowActions";
  import type { ChecksumAlgo } from "../types";
  import InspectorDrawer from "./InspectorDrawer.svelte";
  import type { SettingsTab } from "./SettingsModal.svelte";

  let {
    deck,
    inspector,
    prefs,
    notices,
    dock,
    actions,
    onClose,
    onOpenSettings,
  }: {
    deck: Deck;
    inspector: Inspector;
    prefs: Preferences;
    notices: Notices;
    dock: "bottom" | "right";
    actions: RowActions;
    onClose: () => void;
    onOpenSettings: (tab: SettingsTab) => void;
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
