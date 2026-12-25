<script lang="ts">
  import type { RowActions } from "../../rowActions";
  import {
    canCancel,
    canHandOff,
    canOpen,
    canPause,
    canRefresh,
    canRelink,
    canResume,
  } from "../../rowState";
  import type { DownloadRow } from "../../types";
  import Menu, { type MenuItem } from "../Menu.svelte";

  let {
    x,
    y,
    rows,
    ids,
    actions,
    onClose,
  }: {
    x: number;
    y: number;
    /** The selected downloads that are in memory. */
    rows: DownloadRow[];
    /** All selected downloads. */
    ids: string[];
    actions: RowActions;
    onClose: () => void;
  } = $props();

  /** More windows than this at once would only be a mistake. */
  const MAX_OPEN = 10;

  const several = $derived(ids.length > 1);
  const metered = $derived(rows.every((r) => r.pauseReason === "metered"));

  const items = $derived.by((): MenuItem[] => {
    const only = several ? undefined : rows[0];
    const idsOf = (can: (r: DownloadRow) => boolean) => rows.filter(can).map((r) => r.id);
    const count = (n: number) => (several ? ` ${n}` : "");
    const openable = idsOf(canOpen);
    const resumable = idsOf(canResume);
    const pausable = idsOf(canPause);
    const sendable = rows.filter(canHandOff);
    const cancellable = idsOf(canCancel);
    const list: (MenuItem | false | undefined)[] = [
      openable.length > 0 &&
        openable.length <= MAX_OPEN && {
          label: `Open${count(openable.length)}`,
          icon: "external",
          run: () => openable.forEach((id) => actions.open(id)),
        },
      openable.length > 0 &&
        openable.length <= MAX_OPEN && {
          label: "Show in folder",
          icon: "folder",
          run: () => openable.forEach((id) => actions.reveal(id)),
        },
      resumable.length > 0 && {
        label: metered ? "Resume anyway" : `Resume${count(resumable.length)}`,
        icon: "play",
        first: true,
        run: () => actions.resume(resumable),
      },
      pausable.length > 0 && {
        label: `Pause${count(pausable.length)}`,
        icon: "pause",
        first: resumable.length === 0,
        run: () => actions.pause(pausable),
      },
      only &&
        canRefresh(only) && {
          label: "New link…",
          icon: "refresh",
          run: () => actions.refresh(only),
        },
      only &&
        canRelink(only) && { label: "Locate file…", icon: "link", run: () => actions.relink(only) },
      sendable.length > 0 && {
        label: `Send${count(sendable.length)} to another computer…`,
        icon: "server",
        run: () => actions.handOff(sendable),
      },
      only && { label: "Details", icon: "info", run: () => actions.inspect(only) },
      rows.length > 0 && {
        label: several ? `Copy ${rows.length} URLs` : "Copy URL",
        icon: "copy",
        first: true,
        run: () => actions.copyUrls(rows),
      },
      cancellable.length > 0 && {
        label: several ? `Cancel ${cancellable.length}` : "Cancel download",
        icon: "ban",
        run: () => actions.cancel(cancellable),
      },
      {
        label: "Remove from list",
        icon: "trash",
        danger: true,
        first: true,
        run: () => actions.remove(ids, false),
      },
      {
        label: several ? `Delete ${ids.length} files…` : "Delete file…",
        icon: "trash",
        danger: true,
        run: () => actions.remove(ids, true),
      },
    ];
    return list.filter((item): item is MenuItem => !!item);
  });
</script>

<Menu
  {x}
  {y}
  label={several ? `Actions for ${ids.length} downloads` : "Actions"}
  {items}
  {onClose}
/>
