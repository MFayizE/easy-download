import { canHavePassword, isArchive } from "./fileKind";

/** What the user chose for new archives. */
export interface ExtractWish {
  extract: boolean;
  /** What happens without a choice. */
  usual: boolean;
  password: string;
}

/** What to tell the daemon about the file `name`: nothing when the settings say the same. */
export function wishFor(
  name: string,
  { extract, usual, password }: ExtractWish,
): { extract?: boolean; password?: string } {
  if (!isArchive(name)) return {};
  const secret = extract && password !== "" && canHavePassword(name);
  if (extract === usual && !secret) return {};
  return { extract, ...(secret && { password }) };
}
