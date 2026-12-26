/**
 * Stands in for Tauri in the page: answers every command from memory and records the calls in
 * `window.__calls`. It runs inside the page, so it must not use anything from outside.
 *
 * @param {{ empty?: boolean, browserWorks?: boolean, theme?: string, prefs?: object,
 *   saveArchive?: boolean, progress?: string[], canContinue?: boolean, queues?: object[], autoExtract?: boolean, archivePasswords?: string[] }} options
 */
export function mockTauri(options) {
  const now = Date.now();
  const row = (id, filename, state, over = {}) => ({
    id,
    state,
    url: `https://downloads.example.com/files/${filename}`,
    filename,
    destDir: "D:\\Downloads",
    totalBytes: 734_003_200,
    downloadedBytes: state === "Completed" ? 734_003_200 : 312_475_648,
    category: "Programs",
    filePresence: state === "Completed" ? "Present" : "NotFinalized",
    errorCode: null,
    createdAt: now - 3_600_000,
    updatedAt: now,
    completedAt: state === "Completed" ? now : null,
    pauseReason: null,
    ...over,
  });
  const HOUR = 3_600_000;
  let startup = { available: true, on: false };
  const browser = (id, over = {}) => ({
    browser: id,
    state: "absent",
    detail: "Not registered",
    hostPath: null,
    mode: null,
    manifestPath: null,
    registryKey: null,
    onThisComputer: true,
    extension: "manual",
    lastContactMs: null,
    sharedWith: [],
    ...over,
  });
  const running = { speedBps: 12_400_000, etaSecs: 94, protocol: "h2" };
  const rows = options.empty
    ? []
    : [
        row("r1", "ubuntu-26.04-desktop-amd64.iso", "Running", running),
        row("r2", "conference-keynote-2160p.mkv", "Running", {
          ...running,
          category: "Video",
          url: "https://media.example.org/talks/keynote.mkv",
          totalBytes: 4_831_838_208,
          downloadedBytes: 3_624_000_000,
          speedBps: 9_800_000,
          etaSecs: 123,
        }),
        row("r3", "debian-13-netinst", "Running", {
          category: "torrent",
          etaSecs: 610,
          torrent: { activity: "downloading", uploadedBytes: 0, shareGoalBytes: 0 },
        }),
        row("r4", "field-recordings.flac", "Queued", { category: "Music", downloadedBytes: 0 }),
        row("r5", "annual-report-2026.pdf", "Paused", {
          category: "Documents",
          totalBytes: 8_400_000,
          downloadedBytes: 5_100_000,
        }),
        row("r6", "holiday-photos.zip", "Completed", {
          category: "Archives",
          createdAt: now - 26 * HOUR,
        }),
        row("r7", "design-tokens.png", "Completed", {
          category: "Images",
          totalBytes: 412_000,
          createdAt: now - 75 * HOUR,
        }),
        row("r8", "old-installer.exe", "Completed", { filePresence: "Missing" }),
        row("r9", "expired-link.tar.zst", "AwaitingRefresh", {
          category: "Archives",
          errorMessage: "The link has expired, or the site wants you to sign in (HTTP 403)",
        }),
        row("r10", "broken-mirror.deb", "Failed", {
          errorCode: "http_status",
          errorMessage: "The server does not have this file (HTTP 404)",
        }),
      ];
  const count = (key) =>
    rows.reduce((all, r) => ({ ...all, [r[key]]: (all[r[key]] ?? 0) + 1 }), {});
  const prefs = {
    theme: options.theme ?? "light",
    density: "default",
    sidebarCollapsed: false,
    sidebarWidth: 224,
    drawerOpen: false,
    drawerHeight: 280,
    drawerDock: "right",
    dropBasketEnabled: false,
    recentCommands: [],
    columns: [],
    sort: { field: "createdAt", dir: "desc" },
    silentMode: false,
    clipboardMonitor: false,
    mediaPlayerPath: null,
    meteredOfferSeen: true,
    firstRunDismissed: false,
    welcomeSeen: true,
    ...options.prefs,
  };
  const settings = {
    defaultDestDir: "D:\\Downloads",
    overflowDir: null,
    maxConcurrentDownloads: 4,
    defaultMaxConnsPerDownload: 8,
    writeBufferMb: 16,
    globalMaxBps: null,
    http3Mode: "auto",
    overwriteExisting: false,
    sqliteSynchronousFull: false,
    pauseOnMetered: false,
    keepAwake: true,
    queues: options.queues ?? [],
    watchDir: null,
  };
  const segments = Array.from({ length: 8 }, (_, i) => ({
    segmentId: i,
    startOffset: i * 91_750_400,
    endOffset: (i + 1) * 91_750_400 - 1,
    verifiedCursor: i * 91_750_400 + 39_000_000,
    state: "Active",
    speedBps: 1_550_000,
  }));
  const detail = (id) => {
    const summary = rows.find((r) => r.id === id);
    const done = summary.state === "Completed";
    return {
      summary,
      finalPath: done ? `D:\\Downloads\\${summary.filename}` : null,
      finalUrl: summary.url,
      referrerUrl: null,
      sourceTitle: null,
      acceptRanges: true,
      etag: '"5f2b-61c"',
      lastModified: null,
      contentType: null,
      computedBlake3: done ? "ab".repeat(32) : null,
      computedSha256: done ? "cd".repeat(32) : null,
      expectedChecksumAlgo: null,
      expectedChecksumHex: null,
      tags: [],
      notes: "",
      errorMessage: summary.state === "Failed" ? "The server answered 404 Not Found." : null,
      protocol: "h2",
      motwMechanism: null,
      requestHeaderNames: ["Cookie"],
      handoff: null,
      postprocStatus: null,
      postprocMessage: null,
      signature: null,
      segments,
    };
  };
  const added = { id: "new", state: "Queued", duplicateOf: null };
  const answers = {
    get_connection_state: () => ({
      state: "connected",
      daemonVersion: "0.1.0",
      portable: false,
    }),
    get_portable_status: () => ({
      portable: false,
      dataDir: null,
      daemonPortable: false,
      modeMismatch: false,
      platform: "windows",
      webviewCacheCaveat: false,
      caveat: null,
    }),
    get_ui_preferences: () => prefs,
    update_ui_preferences: ({ patch }) => Object.assign(prefs, patch),
    take_pending_urls: () => [],
    get_stats: () => ({
      countsByState: count("state"),
      countsByCategory: count("category"),
      globalBps: options.empty ? 0 : 24_800_000,
      active: options.empty ? 0 : 3,
      queued: options.empty ? 0 : 1,
      throttleReason: "none",
      effectiveMaxBps: null,
      meteredStatus: "unmetered",
    }),
    // Narrows the list like the daemon does.
    list_downloads: ({ args = {} }) => {
      const { states, category, minBytes = 0, createdAfterMs = 0 } = args;
      const items = rows.filter(
        (r) =>
          (!states?.length || states.includes(r.state)) &&
          (!category || r.category.toLowerCase() === category.toLowerCase()) &&
          (r.totalBytes ?? 0) >= minBytes &&
          r.createdAt >= createdAfterMs,
      );
      return { items, nextCursor: null };
    },
    search_history: ({ args }) => {
      const items = rows.filter((r) => r.filename.includes(args.query));
      return { items, totalEstimate: items.length, elapsedMs: 1 };
    },
    get_download_detail: ({ args }) => detail(args.id),
    get_download_diagnostics: ({ args }) => ({
      id: args.id,
      state: "Running",
      cause: "server_per_conn_cap",
      evidence: { speed_bps: 12_400_000 },
    }),
    get_download_peers: ({ args }) => ({
      id: args.id,
      isTorrent: true,
      peerCount: 1,
      bytesFromPeers: 1000,
      bytesFromWebseeds: 0,
      webseeds: [],
      peers: [
        {
          addr: "192.0.2.7:6881",
          bytesDownloaded: 1000,
          bytesUploaded: 0,
          connected: true,
          evicted: false,
        },
      ],
    }),
    get_recent_folders: () => ["D:\\ISOs", "D:\\Media\\Video", "E:\\Work", "E:\\Backup", "F:\\USB"],
    add_url: () => added,
    enqueue_torrent: () => added,
    enqueue_stream: () => added,
    enqueue_torrent_file: () => ({ cancelled: false, added }),
    enqueue_metalink_file: () => ({ cancelled: true, added: null }),
    parse_curl_command: () => ({
      url: "https://downloads.example.com/from-curl.bin",
      headers: [{ name: "Cookie", value: "session=1" }],
      filename: "from-curl.bin",
      warnings: [],
    }),
    inspect_stream: () => ({
      supported: true,
      reason: null,
      drmProtected: false,
      kind: "hls",
      variants: [
        { id: 0, width: 1920, height: 1080, bandwidth: 5_000_000, codecs: "avc1", supported: true },
        { id: 1, width: 1280, height: 720, bandwidth: 2_500_000, codecs: "avc1", supported: true },
      ],
      audio: [{ id: 0, name: "English", language: "en", default: true }],
      durationMs: 5_400_000,
      estimatedBytes: 3_375_000_000,
    }),
    get_disk_space: () => ({
      availableBytes: 214_748_364_800,
      totalBytes: 1_000_204_886_016,
      fsKind: "NTFS",
      lowSpace: false,
    }),
    get_settings: () => settings,
    update_settings: ({ patch }) => Object.assign(settings, patch),
    list_rules: () => [],
    get_schedule: () => ({
      enabled: false,
      slots: Array.from({ length: 168 }, () => ({ mode: "unlimited" })),
      adaptive: {
        enabled: false,
        spikeThresholdMs: 50,
        minFloorBps: 262_144,
        detectFullscreen: false,
      },
    }),
    // The daemon leaves out what is empty.
    get_network_settings: () => ({ dns_mode: "system", vpn_kill_switch: false }),
    list_network_interfaces: () => [],
    get_postproc_settings: () => ({
      settings: {
        sibling_checksum_autofetch: true,
        auto_extract: options.autoExtract ?? false,
        delete_archive_after_extract: false,
        av: { enabled: false, engine: "auto", executable: null },
        virustotal_enabled: false,
        hook: { enabled: false, executable: "", args_template: [], timeout_secs: 60 },
        webhooks: [],
      },
      vault_configured: {
        virustotal_api_key: false,
        webhooks: [],
        archive_passwords: options.archivePasswords ?? [],
        s3_access_key: false,
        s3_secret_key: false,
        hf_token: false,
        github_token: false,
        ssh_private_key: false,
        ssh_passphrase: false,
        sftp_password: false,
        ftp_password: false,
        proxy_password: false,
        site_logins: [],
        memory_only: false,
      },
    }),
    list_sidecars: () => [
      { name: "yt-dlp", managed_install: true, installed: options.helpers === "ready" },
      { name: "deno", managed_install: true, installed: options.helpers === "ready" },
      { name: "node" },
      options.helpers === "none"
        ? { name: "ffmpeg", managed_install: true }
        : { name: "ffmpeg", managed_install: true, installed: true, version: "9.1", path: "C:\\Tools\\ffmpeg.exe" },
    ].map((tool) => ({
      installed: false,
      version: null,
      path: null,
      license_disclosure: "Its own licence applies.",
      below_minimum: false,
      managed_install: false,
      ...tool,
    })),
    check_sidecar_update: () => ({
      installed: "0.1.0",
      latest: options.newVersion ?? "0.1.0",
      update_available: options.newVersion !== undefined,
      download_bytes: 0,
    }),
    list_remotes: () => [
      { id: "nas", label: "Home server", url: "https://nas.example:8443", pinSha256: "3f".repeat(32) },
    ],
    list_signing_keys: () => [
      { id: "7F3A51C09D4E2B18", name: "Example Linux", publicKey: "RWQYK06dwFE6fw".padEnd(56, "x") },
    ],
    native_host_status: () => [
      browser("chrome", { sharedWith: ["brave"] }),
      browser("edge", { state: "installed" }),
      browser("firefox", options.browserWorks ? { state: "installed", lastContactMs: now - 3_600_000 } : {}),
      browser("brave", { onThisComputer: false, sharedWith: ["chrome"] }),
      browser("chromium", { onThisComputer: false }),
    ],
    open_extension_folder: () => ({
      path: "C:\\Users\\Alexandra\\AppData\\Local\\downdeck-data\\browser-extension\\Downdeck extension",
    }),
    get_app_info: () => ({
      desktopVersion: "0.1.0",
      daemonVersion: "0.1.0",
      os: "windows",
      arch: "x86_64",
      portable: false,
    }),
    get_clipboard_monitor: () => false,
    get_start_with_computer: () => startup,
    set_start_with_computer: ({ args }) => (startup = { ...startup, on: args.enabled }),
    verify_receipt_file: () => ({
      cancelled: false,
      valid: true,
      problem: null,
      signerFingerprint: "ab12 cd34",
      fileMatches: null,
      contents: {
        filename: "holiday-photos.zip",
        sourceUrl: "https://downloads.example.com/files/holiday-photos.zip",
        totalBytes: 734_003_200,
        blake3: "ab".repeat(32),
        sha256: null,
        issuedAt: now,
        completedAt: now,
        signatureStatus: "not_checked",
      },
    }),
    get_save_prompt: () => ({
      items: (options.saveArchive ? rows.slice(5, 6) : rows.slice(0, 1)).map((r) => ({
        ...r,
        site: "downloads.example.com",
        folder: r.destDir,
      })),
      recentFolders: ["D:\\Downloads", "D:\\Videos", "E:\\Work\\Projects"],
      autoExtract: options.autoExtract ?? false,
      theme: prefs.theme,
    }),
    pick_save_folder: () => ({ path: "E:\\Archive" }),
    get_progress_window: () => ({
      items: (options.progress ?? []).map((id) => {
        // Like in the real answer, the speed comes only with the progress.
        const summary = { ...rows.find((r) => r.id === id), speedBps: undefined, etaSecs: undefined };
        const part = (summary.totalBytes ?? 0) / 8;
        const share = [0.62, 0.55, 0.48, 0.44, 0.41, 0.36, 0.31, 0.25];
        return {
          row: summary,
          acceptRanges: options.canContinue ?? true,
          postprocStatus: null,
          postprocMessage: null,
          segments: share.map((s, i) => ({
            segmentId: i,
            startOffset: i * part,
            endOffset: (i + 1) * part - 1,
            verifiedCursor: Math.floor((i + (summary.state === "Completed" ? 1 : s)) * part),
            state: "Active",
            speedBps: summary.state === "Running" ? 1_550_000 : 0,
          })),
        };
      }),
      stats: answers.get_stats(),
      closeWhenDone: false,
      shows: true,
      theme: prefs.theme,
    }),
    get_basket_recent: () => ({
      items: rows.slice(0, 5).map((r) => ({ id: r.id, label: r.filename, state: r.state })),
      globalBps: 24_800_000,
      isWayland: false,
      theme: prefs.theme,
    }),
  };

  window.__calls = [];
  const listeners = new Map();
  let nextId = 1;
  /** Sends an event of the backend to the page. */
  window.__emit = (event, payload) =>
    (listeners.get(event) ?? []).forEach((id) => window[`_${id}`]?.({ event, id, payload }));
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener: () => {} };
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: "main" }, currentWebview: { label: "main" } },
    transformCallback(callback) {
      const id = nextId++;
      window[`_${id}`] = callback;
      return id;
    },
    unregisterCallback: () => {},
    async invoke(cmd, args = {}) {
      if (cmd === "plugin:event|listen") {
        listeners.set(args.event, [...(listeners.get(args.event) ?? []), args.handler]);
        return args.handler;
      }
      if (cmd.startsWith("plugin:")) return null;
      window.__calls.push({ cmd, args });
      const answer = answers[cmd];
      return answer ? structuredClone(answer(args)) : null;
    },
  };
}
