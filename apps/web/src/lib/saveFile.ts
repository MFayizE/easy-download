/** Characters that a file system refuses, or that hide or reorder the rest of a name. */
const UNSAFE = /[\p{Cc}\p{Cf}\p{Zl}\p{Zp}<>:"/\\|?*]/gu;

/** The name was safe for the server. This makes it safe for the device in front of the user. */
export function receiptName(filename: string): string {
  const name = [...filename.replace(UNSAFE, "_")].slice(0, 120).join("").replace(/^[\s.]+/, "");
  return `${name || "download"}.downdeck-receipt.json`;
}

/**
 * Hands a file to the browser's own download. The CSP stays as it is: nothing is loaded into the
 * page, and the address exists only until the browser has taken the file.
 */
export function saveFile(file: Blob, name: string): void {
  const url = URL.createObjectURL(file);
  try {
    const link = document.createElement("a");
    link.href = url;
    link.download = name;
    link.click();
  } finally {
    URL.revokeObjectURL(url);
  }
}
