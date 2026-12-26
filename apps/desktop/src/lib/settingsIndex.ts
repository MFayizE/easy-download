import type { IconName } from "./brand/icons";

interface Entry {
  id: string;
  label: string;
  /** Other words that a user may search for. */
  words: string;
}

interface Section {
  id: string;
  label: string;
  icon: IconName;
  items: readonly Entry[];
}

/** The sections of the settings and what is in them, in the order of the display. */
export const SECTIONS = [
  {
    id: "general",
    label: "General",
    icon: "sliders",
    items: [
      { id: "theme", label: "Theme", words: "dark light colour color appearance" },
      { id: "density", label: "Row height", words: "density compact comfortable" },
      { id: "folder", label: "Default folder", words: "destination directory path save" },
      { id: "overflow", label: "Overflow folder", words: "disk full space second drive" },
      { id: "watch-folder", label: "Watch folder", words: "torrent metalink text links import automatic" },
      { id: "overwrite", label: "Overwrite existing files", words: "replace rename duplicate" },
      { id: "start-with-computer", label: "Start with the computer", words: "autostart startup boot login sign in windows tray" },
      { id: "clipboard", label: "Watch the clipboard", words: "copy url link monitor" },
      { id: "ask-where", label: "Ask where to save", words: "browser folder location prompt window" },
      { id: "show-progress", label: "Show the progress of new downloads", words: "window popup status speed" },
      { id: "silent", label: "Silent mode", words: "tray notifications toast quiet" },
      { id: "sound", label: "Sound when a download is complete", words: "chime audio quiet hours night" },
      { id: "backup", label: "Backup", words: "export import restore file json move" },
    ],
  },
  {
    id: "network",
    label: "Speed and network",
    icon: "speed",
    items: [
      { id: "limit", label: "Speed limit", words: "global bandwidth throttle cap" },
      { id: "concurrent", label: "Downloads at the same time", words: "concurrent parallel queue" },
      { id: "connections", label: "Connections per download", words: "segments threads" },
      { id: "metered", label: "Pause on metered connections", words: "hotspot mobile data" },
      { id: "awake", label: "Keep the computer awake", words: "sleep standby energy power night" },
      { id: "http3", label: "HTTP/3", words: "quic protocol h3" },
      { id: "write-buffer", label: "Write buffer", words: "advanced memory disk cache" },
      { id: "sqlite", label: "Synchronous database writes", words: "advanced sqlite full power loss" },
      { id: "schedule", label: "Weekly schedule", words: "7x24 time night throttling adaptive" },
      { id: "dns", label: "DNS over HTTPS", words: "doh resolver cloudflare quad9" },
      { id: "proxy", label: "Proxy", words: "socks5 http server company work tor" },
      { id: "interface", label: "Network interface and VPN kill switch", words: "bind adapter" },
      { id: "dht", label: "Peers for torrents (DHT)", words: "magnet bittorrent share seed privacy" },
      { id: "connection-check", label: "Connection check", words: "diagnostics latency test" },
    ],
  },
  {
    id: "routing",
    label: "Rules and automation",
    icon: "filter",
    items: [
      { id: "rules", label: "Routing rules", words: "category folder sort filename template" },
      { id: "queues", label: "Queues", words: "named night hours schedule limit order" },
      { id: "extract", label: "Extract archives", words: "unzip zip rar 7z password unpack checksum sibling" },
      { id: "webhooks", label: "Webhooks", words: "discord telegram ntfy notify" },
      { id: "hook", label: "Run a program", words: "advanced hook script argv command" },
      { id: "power", label: "When all downloads are done", words: "power sleep shut down queue" },
    ],
  },
  {
    id: "browser",
    label: "Browser and video",
    icon: "globe",
    items: [
      { id: "extension", label: "Browser extension", words: "chrome edge firefox native host" },
      { id: "media-tools", label: "Helpers for video", words: "yt-dlp deno node ffmpeg sidecar media tools youtube" },
      { id: "player", label: "Media player", words: "preview vlc mpv" },
    ],
  },
  {
    id: "security",
    label: "Security",
    icon: "shield",
    items: [
      { id: "scan", label: "Virus checks", words: "antivirus av virustotal malware scan" },
      { id: "credentials", label: "Credential vault", words: "password token s3 github ssh sftp ftp login sites sign in" },
      { id: "receipt", label: "Verify a receipt", words: "proof checksum tamper" },
      { id: "keys", label: "Signing keys", words: "minisign publisher signature" },
      { id: "host-keys", label: "SFTP server keys", words: "advanced tofu known_hosts fingerprint" },
    ],
  },
  {
    id: "remotes",
    label: "Other computers",
    icon: "server",
    items: [
      { id: "remote-list", label: "Saved computers", words: "nas hand off api key tls pin certificate phone qr code" },
    ],
  },
  {
    id: "about",
    label: "About",
    icon: "info",
    items: [
      { id: "version", label: "Version", words: "daemon build system portable mode data" },
      { id: "log", label: "Log", words: "file error fault problem support" },
      { id: "updates", label: "Updates", words: "updater new release installer" },
      { id: "shortcuts", label: "Keyboard shortcuts", words: "f1 keys help" },
      { id: "licenses", label: "Licenses", words: "third-party open source font privacy telemetry" },
    ],
  },
] as const satisfies readonly Section[];

export type SectionId = (typeof SECTIONS)[number]["id"];
type EntryId = (typeof SECTIONS)[number]["items"][number]["id"];
/** A section, or one setting in it. */
export type SettingsTarget = SectionId | EntryId;

/** The `id` attribute of a setting in the document. */
export const anchor = (id: EntryId): string => `set-${id}`;

export const sectionOf = (target: SettingsTarget): SectionId =>
  SECTIONS.find((s) => s.id === target || s.items.some((i) => i.id === target))?.id ?? "general";

export interface Match {
  id: EntryId;
  label: string;
  section: string;
}

/** Settings that contain every word of `query`. */
export function searchSettings(query: string): Match[] {
  const words = query.toLowerCase().split(/\s+/).filter(Boolean);
  if (words.length === 0) return [];
  // What has the word in its name comes before what only has to do with it.
  const named = ({ label }: Match) => Number(words.every((word) => label.toLowerCase().includes(word)));
  return SECTIONS.flatMap((section) =>
    section.items
      .filter((item) => {
        const text = `${item.label} ${item.words} ${section.label}`.toLowerCase();
        return words.every((word) => text.includes(word));
      })
      .map(({ id, label }) => ({ id, label, section: section.label })),
  ).sort((a, b) => named(b) - named(a));
}
