import { hostMatchesRules } from "./settings";
import type { DownloadLike, ExtensionSettings } from "./types";

export interface CredentialApi {
  hasCookiesPermission(url: string): Promise<boolean>;
  getAllCookies(details: { url: string; storeId: string }): Promise<Array<{ name: string; value: string }>>;
  getAllCookieStores(): Promise<Array<{ id: string; tabIds: number[] }>>;
  getTabCookieStoreId?(tabId: number): Promise<string | undefined>;
}

/**
 * Resolves the exact browser cookie store ID for a download:
 * - Firefox: `item.cookieStoreId` first, then originating tab's `cookieStoreId`.
 * - Chromium: originating `tabId` mapped via `getAllCookieStores()`.
 * - When `allowDefaultFallback` is true (explicit per-action consent on a non-incognito
 *   extension page), falls back strictly to the default non-incognito store (`"0"` or
 *   `"firefox-default"`), never private/incognito stores.
 * Unknown store => returns `null` (caller MUST send NO cookies).
 */
export async function resolveStoreId(
  item: Pick<DownloadLike, "cookieStoreId"> & { incognito?: boolean },
  tabId: number,
  api: Pick<CredentialApi, "getAllCookieStores" | "getTabCookieStoreId">,
  allowDefaultFallback = false,
): Promise<string | null> {
  if (item.incognito === true) {
    return null;
  }
  if (typeof item.cookieStoreId === "string" && item.cookieStoreId.length > 0) {
    if (item.cookieStoreId === "firefox-private") return null;
    return item.cookieStoreId;
  }
  if (tabId >= 0 && api.getTabCookieStoreId) {
    try {
      const fromTab = await api.getTabCookieStoreId(tabId);
      if (fromTab === "firefox-private") return null;
      if (fromTab) return fromTab;
    } catch {
      // Fall through to getAllCookieStores.
    }
  }
  try {
    const stores = await api.getAllCookieStores();
    if (tabId >= 0) {
      for (const store of stores) {
        if (store.tabIds.includes(tabId)) {
          return store.id === "firefox-private" ? null : store.id;
        }
      }
    }
    if (allowDefaultFallback) {
      const def = stores.find((s) => s.id === "0" || s.id === "firefox-default");
      if (def) return def.id;
    }
  } catch {
    return null;
  }
  return null;
}

export function isAuthLikeError(code: string, httpStatus?: number): boolean {
  if (httpStatus === 401 || httpStatus === 403 || httpStatus === 429) return true;
  return /auth|awaitingrefresh|awaiting_refresh|401|403/i.test(code);
}

/**
 * Builds consented request headers strictly at send time in a local object.
 * Cookies are NEVER written to storage, DOM, or logs; returned reference is dropped after postMessage.
 */
export async function readConsentedHeaders(
  effUrl: string,
  host: string,
  item: Pick<DownloadLike, "cookieStoreId">,
  tabId: number,
  settings: Pick<ExtensionSettings, "trustedHosts">,
  api: CredentialApi,
  forceCookieConsent = false,
): Promise<{
  headers?: Record<string, string>;
  consent: { cookies: boolean; authorization: boolean };
}> {
  const consent = { cookies: false, authorization: false };
  const trusted = forceCookieConsent || hostMatchesRules(host, settings.trustedHosts);
  if (!trusted) return { consent };

  let permitted: boolean;
  try {
    permitted = await api.hasCookiesPermission(effUrl);
  } catch {
    return { consent };
  }
  if (!permitted) return { consent };

  const storeId = await resolveStoreId(item, tabId, api, forceCookieConsent);
  if (!storeId) return { consent };

  let list: Array<{ name: string; value: string }>;
  try {
    list = await api.getAllCookies({ url: effUrl, storeId });
  } catch {
    return { consent };
  }
  if (list.length === 0) return { consent };

  const cookieHeader = list.map((c) => `${c.name}=${c.value}`).join("; ");
  if (!cookieHeader || cookieHeader.length > 8192) return { consent };

  consent.cookies = true;
  return {
    headers: { Cookie: cookieHeader },
    consent,
  };
}
