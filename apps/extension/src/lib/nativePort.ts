export const NATIVE_HOST_NAME = "io.github.mfayize.downdeck.native_host";
export const NATIVE_PROTOCOL_VERSION = 1;
export const IDLE_CLOSE_MS = 20_000;
export const MAX_RECONNECT_ATTEMPTS = 3;
export const DEFAULT_REQUEST_TIMEOUT_MS = 10_000;

export interface NativePortLike {
  postMessage(msg: Record<string, unknown>): void;
  disconnect(): void;
  onMessage: { addListener(fn: (msg: unknown) => void): void };
  onDisconnect: { addListener(fn: () => void): void };
}

export interface NativeErrorBody {
  code: string;
  message: string;
  supported?: number[];
  http?: number;
  daemon_code?: string;
}

export interface NativeReply {
  v: number;
  rid?: number | null;
  ok: boolean;
  error?: NativeErrorBody;
  [key: string]: unknown;
}

export interface NativeEventMessage {
  v: number;
  event: string;
  [key: string]: unknown;
}

export interface NativeClientDeps {
  connect(hostName: string): NativePortLike;
  getLastError(): string | undefined;
  onEvent?: (evt: NativeEventMessage) => void;
  onDisconnect?: (reason: string) => void;
  onVersionMismatch?: () => void;
  idleCloseMs?: number;
  now?: () => number;
  random?: () => number;
}

export class NativeClientError extends Error {
  constructor(
    public readonly code: string,
    message: string,
    public readonly http?: number,
    public readonly daemonCode?: string,
  ) {
    super(message);
    this.name = "NativeClientError";
  }
}

interface PendingCall {
  resolve: (value: NativeReply) => void;
  reject: (err: NativeClientError) => void;
  timer: ReturnType<typeof setTimeout>;
}

export function computeBackoffMs(attempt: number, random = Math.random): number {
  const base = Math.min(30_000, 1_000 * 2 ** Math.max(0, attempt));
  const jitter = Math.floor(random() * 250);
  return Math.min(30_000, base + jitter);
}

/**
 * On-demand Native Messaging client:
 * - Connects lazily on first request; disconnects after `20 s` idle so MV3 workers sleep.
 * - Correlates replies by `rid`; forwards unsolicited `{ v, event, ... }` frames.
 * - Never polls in a loop when the native host is missing.
 */
export class NativePortClient {
  private port: NativePortLike | null = null;
  private nextRid = 1;
  private pending = new Map<number, PendingCall>();
  /** Requests whose time is over, but whose reply still matters. They end with the port. */
  private late = new Map<number, (reply: NativeReply) => void>();
  private idleTimer: ReturnType<typeof setTimeout> | null = null;
  private versionMismatch = false;
  private readonly idleCloseMs: number;

  constructor(private readonly deps: NativeClientDeps) {
    this.idleCloseMs = deps.idleCloseMs ?? IDLE_CLOSE_MS;
  }

  public isConnected(): boolean {
    return this.port !== null;
  }

  public hasVersionMismatch(): boolean {
    return this.versionMismatch;
  }

  public resetVersionMismatch(): void {
    this.versionMismatch = false;
  }

  public disconnect(): void {
    this.clearIdleTimer();
    const p = this.port;
    this.port = null;
    this.late.clear();
    if (p) {
      try {
        p.disconnect();
      } catch {
        // Ignore disconnect races.
      }
    }
    this.rejectAllPending(new NativeClientError("host_disconnected", "Native host disconnected."));
  }

  private clearIdleTimer(): void {
    if (this.idleTimer !== null) {
      clearTimeout(this.idleTimer);
      this.idleTimer = null;
    }
  }

  private armIdleTimer(): void {
    this.clearIdleTimer();
    if (this.pending.size > 0 || !this.port) return;
    this.idleTimer = setTimeout(() => {
      if (this.pending.size === 0) this.disconnect();
    }, this.idleCloseMs);
  }

  private ensureConnected(): NativePortLike {
    if (this.port) return this.port;
    let port: NativePortLike;
    try {
      port = this.deps.connect(NATIVE_HOST_NAME);
    } catch {
      throw new NativeClientError("host_missing", "Native messaging host is not installed.");
    }
    this.port = port;
    port.onMessage.addListener((raw) => this.handleMessage(raw));
    port.onDisconnect.addListener(() => {
      const lastErr = this.deps.getLastError() ?? "Native host disconnected.";
      this.clearIdleTimer();
      this.port = null;
      this.late.clear();
      const code = /not found|forbidden|specified native messaging host/i.test(lastErr)
        ? "host_missing"
        : "host_disconnected";
      this.rejectAllPending(new NativeClientError(code, lastErr));
      this.deps.onDisconnect?.(lastErr);
    });
    return port;
  }

  private handleMessage(raw: unknown): void {
    if (!raw || typeof raw !== "object") {
      this.rejectAllPending(new NativeClientError("malformed_response", "Invalid host message."));
      this.disconnect();
      return;
    }
    const msg = raw as Record<string, unknown>;
    if (typeof msg.event === "string" && msg.v === NATIVE_PROTOCOL_VERSION) {
      this.deps.onEvent?.(msg as unknown as NativeEventMessage);
      return;
    }
    if (typeof msg.ok !== "boolean" || typeof msg.v !== "number") {
      this.rejectAllPending(new NativeClientError("malformed_response", "Malformed host reply."));
      this.disconnect();
      return;
    }
    const rid = typeof msg.rid === "number" ? msg.rid : null;
    if (rid === null) {
      const errObj = msg.error as NativeErrorBody | undefined;
      if (errObj?.code === "unsupported_version") {
        this.versionMismatch = true;
        this.deps.onVersionMismatch?.();
      }
      this.rejectAllPending(
        new NativeClientError(
          errObj?.code ?? "malformed_response",
          errObj?.message ?? "Host error.",
          errObj?.http,
          errObj?.daemon_code,
        ),
      );
      return;
    }
    const call = this.pending.get(rid);
    if (!call) {
      const onLate = this.late.get(rid);
      this.late.delete(rid);
      if (msg.ok) onLate?.(msg as unknown as NativeReply);
      return;
    }
    this.pending.delete(rid);
    clearTimeout(call.timer);
    if (msg.ok) {
      call.resolve(msg as unknown as NativeReply);
    } else {
      const errObj = msg.error as NativeErrorBody | undefined;
      if (errObj?.code === "unsupported_version") {
        this.versionMismatch = true;
        this.deps.onVersionMismatch?.();
      }
      call.reject(
        new NativeClientError(
          errObj?.code ?? "host_error",
          errObj?.message ?? "Host reported an error.",
          errObj?.http,
          errObj?.daemon_code,
        ),
      );
    }
    this.armIdleTimer();
  }

  private rejectAllPending(err: NativeClientError): void {
    const entries = [...this.pending.values()];
    this.pending.clear();
    for (const call of entries) {
      clearTimeout(call.timer);
      call.reject(err);
    }
  }

  public request(
    op: string,
    payload: Record<string, unknown> = {},
    timeoutMs = DEFAULT_REQUEST_TIMEOUT_MS,
    onLate?: (reply: NativeReply) => void,
  ): Promise<NativeReply> {
    if (this.versionMismatch && op !== "hello") {
      return Promise.reject(
        new NativeClientError("unsupported_version", "Unsupported native protocol version."),
      );
    }
    let port: NativePortLike;
    try {
      port = this.ensureConnected();
    } catch (err) {
      return Promise.reject(
        err instanceof NativeClientError
          ? err
          : new NativeClientError("host_missing", "Native host unavailable."),
      );
    }
    const rid = this.nextRid;
    this.nextRid = rid >= 0x7fffffff ? 1 : rid + 1;
    this.clearIdleTimer();

    return new Promise<NativeReply>((resolve, reject) => {
      const timer = setTimeout(() => {
        this.pending.delete(rid);
        if (onLate) this.late.set(rid, onLate);
        this.armIdleTimer();
        reject(new NativeClientError("timeout", "Native host request timed out."));
      }, timeoutMs);
      this.pending.set(rid, { resolve, reject, timer });
      try {
        port.postMessage({ v: NATIVE_PROTOCOL_VERSION, rid, op, ...payload });
      } catch {
        this.pending.delete(rid);
        clearTimeout(timer);
        this.armIdleTimer();
        reject(new NativeClientError("host_disconnected", "Failed sending to native host."));
      }
    });
  }
}
