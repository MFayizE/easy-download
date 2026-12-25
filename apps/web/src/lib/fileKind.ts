import type { IconName } from "./brand/icons";

/** What the icon of a download depends on. */
export interface FileLike {
  url: string;
  filename: string;
  category: string;
}

const EXTENSIONS: Partial<Record<IconName, string>> = {
  video: "mp4 mkv webm mov avi m4v mpg mpeg wmv flv ts",
  audio: "mp3 flac ogg oga wav m4a aac opus wma aiff",
  image: "jpg jpeg png gif webp svg bmp tif tiff heic avif ico psd raw",
  archive: "zip 7z rar tar gz tgz bz2 tbz2 xz txz zst tzst lz4 cab",
  document: "pdf doc docx odt rtf txt md epub mobi xls xlsx ods csv ppt pptx odp html json xml",
  program: "exe msi msix appx dmg pkg deb rpm appimage apk iso img bin jar sh",
};
const BY_EXTENSION = new Map(
  Object.entries(EXTENSIONS).flatMap(([icon, list]) =>
    list.split(" ").map((extension) => [extension, icon as IconName] as const),
  ),
);
const BY_CATEGORY: Record<string, IconName> = {
  video: "video",
  videos: "video",
  music: "audio",
  audio: "audio",
  images: "image",
  pictures: "image",
  archives: "archive",
  compressed: "archive",
  documents: "document",
  programs: "program",
};

/** The daemon gives a torrent this category and a made-up address with its info hash. */
export const isTorrent = (row: Pick<FileLike, "url" | "category">): boolean =>
  row.category === "torrent" || /^https:\/\/torrent\.local\//.test(row.url);

/** What Downdeck can extract (`ArchiveFormat::detect` in the daemon). */
export const isArchive = (name: string): boolean =>
  /\.(zip|7z(\.\d{3})?|rar|tar|t(gz|bz2|zst|xz)|tar\.(gz|bz2|zst|xz))$/i.test(name);
/** The other archives have no password. */
export const canHavePassword = (name: string): boolean =>
  /\.(zip|7z(\.\d{3})?|rar)$/i.test(name);

/** The icon for the type of a download: torrent, then file name, then category. */
export function fileIcon(row: FileLike): IconName {
  if (isTorrent(row)) return "torrent";
  const extension = /\.([a-z\d]+)$/i.exec(row.filename)?.[1]?.toLowerCase() ?? "";
  return BY_EXTENSION.get(extension) ?? BY_CATEGORY[row.category.toLowerCase()] ?? "file";
}
