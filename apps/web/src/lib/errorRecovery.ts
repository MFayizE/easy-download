export interface Recovery {
  title: string;
  /** What happened and what helps, in words for everyone. */
  text: string;
  /** Opens the settings, for a cause that the download itself cannot remove. */
  openSettings?: true;
}

interface Row {
  state: string;
  errorCode?: string | null | undefined;
  errorMessage?: string | null | undefined;
  filePresence?: string | undefined;
}

/** By the code that the daemon gives. */
const BY_CODE: Partial<Record<string, Recovery>> = {
  INSUFFICIENT_DISK_SPACE: {
    title: "The disk is full",
    text: "Make some room, or choose another default folder. Then try again.",
    openSettings: true,
  },
  FAT32_SIZE_LIMIT: {
    title: "The file is too large for this drive",
    text: "Its file system holds files up to 4 GB. Choose a folder on another drive.",
    openSettings: true,
  },
  REMOTE_FILE_CHANGED: {
    title: "The file on the server is a new one",
    text: "The part that is here belongs to the old file. Start again from 0.",
  },
  LOCAL_FILE_CORRUPTED: {
    title: "The file does not match its checksum",
    text: "It was damaged or changed on the way. Start again from 0.",
  },
  SSRF_BLOCKED: {
    title: "The link leads into your own network",
    text: "A website can use this to reach your devices. If it is your own server, add the link again and allow it under “Advanced”.",
  },
  UNAUTHORIZED: {
    title: "The site asks for a name and a password",
    text: "Choose “Sign in…” in Downdeck. The download then goes on.",
  },
  VPN_KILL_SWITCH_TRIGGERED: {
    title: "The chosen network is gone",
    text: "The kill switch stopped the download, because your VPN or network interface is off.",
    openSettings: true,
  },
};

/** By what the server or the network answered, for failures without a code of their own. */
const BY_MESSAGE: readonly [RegExp, Recovery][] = [
  [
    /\b(401|403|404|410)\b|forbidden|expired/i,
    {
      title: "The server does not give out this link any more",
      text: "Get a new link on the website. Sign in there first if it asks you to.",
    },
  ],
  [
    /\b(429|503)\b|too many requests/i,
    {
      title: "The server is busy",
      text: "It asked for fewer requests. Wait a few minutes, then try again.",
    },
  ],
  [
    /\b(tls|certificate|dns|resolve|timed? ?out|connection|connect)\b/i,
    {
      title: "The server could not be reached",
      text: "Check your internet connection or VPN, then try again.",
    },
  ],
];

/** Explains a download that needs the user, or `null` when it does not. */
export function describeRecovery(row: Row): Recovery | null {
  if (row.filePresence === "Missing") {
    return {
      title: "The file was moved or deleted",
      text: "It is no longer in its folder. Show Downdeck where it is now.",
    };
  }
  if (row.state === "AwaitingRefresh") {
    return {
      title: "The link has expired",
      text: "Get a new link on the website. The download then goes on where it stopped.",
    };
  }
  if (row.state !== "Failed") return null;
  return (
    BY_CODE[row.errorCode ?? ""] ??
    BY_MESSAGE.find(([pattern]) => pattern.test(row.errorMessage ?? ""))?.[1] ?? {
      title: "The download stopped",
      text: "Try again. What is here already is kept.",
    }
  );
}
