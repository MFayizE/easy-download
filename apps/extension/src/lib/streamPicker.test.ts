import { describe, expect, it } from "vitest";
import { NativeClientError, NativePortClient, type NativePortLike } from "./nativePort";
import {
  audioLabel,
  choiceId,
  cleanTitle,
  enqueueStreamPayload,
  fileNameHint,
  readInspection,
  streamFailure,
  variantLabel,
} from "./streamPicker";

const reply = (over: Record<string, unknown>) => ({ v: 1, rid: 1, ok: true, ...over });
const none = { cookies: false, authorization: false };

describe("inspect_stream replies", () => {
  it("reads qualities and audio tracks and drops malformed ones", () => {
    const got = readInspection(
      reply({
        supported: true,
        drm_status: "clear",
        variants: [
          { id: 0, width: 1920, height: 1080, bandwidth: 5_000_000, codecs: "avc1", supported: true },
          { id: 1, height: "720", supported: "yes" },
          { id: -1, supported: true },
          "x",
        ],
        audio: [{ id: 2, name: "<b>English</b>", language: "en", default: true }, { name: "no id" }],
        duration_ms: 60_000,
        estimated_bytes: 1.5,
      }),
    );
    expect(got).toEqual({
      supported: true,
      drm: false,
      variants: [
        { id: 0, width: 1920, height: 1080, bandwidth: 5_000_000, codecs: "avc1", supported: true },
        { id: 1, supported: false },
      ],
      audio: [{ id: 2, name: "<b>English</b>", language: "en", default: true }],
      durationMs: 60_000,
    });
  });

  it("never treats DRM as supported, whatever else the reply says", () => {
    const got = readInspection(reply({ supported: true, drm_status: "drm_unsupported" }));
    expect(got).toMatchObject({ supported: false, drm: true });
  });

  it("recognizes a host from before the native engine", () => {
    const old = { kind: "hls", is_live: false, drm_status: "clear", drm_systems: [], variants: [] };
    expect(readInspection(reply(old))).toBeNull();
    expect(readInspection(reply({ ...old, drm_status: "drm_unsupported" }))?.drm).toBe(true);
  });
});

describe("enqueue_stream requests", () => {
  it("contain only fields of the closed host type and never a folder", () => {
    const payload = enqueueStreamPayload({
      url: "https://cdn.example/a.m3u8",
      referrer: "https://example.com/",
      headers: { Cookie: "a=1" },
      consent: { cookies: true, authorization: false },
      variantId: 0,
      audioId: 1,
      title: "A page",
    });
    expect(payload).toEqual({
      url: "https://cdn.example/a.m3u8",
      referrer: "https://example.com/",
      headers: { Cookie: "a=1" },
      consent: { cookies: true, authorization: false },
      variant_id: 0,
      audio_id: 1,
      source_title: "A page",
    });
    expect(enqueueStreamPayload({ url: "u", headers: {}, consent: none, title: " \n" })).toEqual({
      url: "u",
      consent: none,
    });
  });

  it("cleans titles, file names and ids to what the host accepts", () => {
    expect(cleanTitle("a\u0000b\r\n  c\u202e d")).toBe("a b c d");
    expect(cleanTitle("\ud800")).toBeUndefined();
    for (const long of ["x".repeat(2000), "😀".repeat(2000), "あ".repeat(400)]) {
      const title = cleanTitle(long) ?? "";
      expect(title.length).toBeGreaterThan(0);
      expect(new TextEncoder().encode(title).length).toBeLessThanOrEqual(512);
    }
    expect(fileNameHint("a/b\\c.mp4")).toBe("a_b_c.mp4");
    expect(fileNameHint("..")).toBeUndefined();
    expect(fileNameHint("あ".repeat(120))).toBeUndefined();
    expect([0, 4294967295, 4294967296, -1, 1.5, "1", null].map(choiceId)).toEqual([
      0, 4294967295, undefined, undefined, undefined, undefined, undefined,
    ]);
  });
});

describe("labels", () => {
  it("name quality and language", () => {
    expect(variantLabel({ id: 0, height: 1080, bandwidth: 5_250_000, supported: true })).toBe(
      "1080p · 5.3 Mbit/s",
    );
    expect(variantLabel({ id: 0, bandwidth: 96_000, supported: false })).toBe("96 kbit/s (not supported)");
    expect(variantLabel({ id: 2, supported: true })).toBe("Quality 3");
    expect(audioLabel({ id: 0, name: "English", language: "en", default: true })).toBe("English (en)");
    expect(audioLabel({ id: 0, name: "en", language: "en", default: true })).toBe("en");
  });
});

describe("failures", () => {
  it("map to one text each", () => {
    const daemon = (http: number, code: string) => new NativeClientError("daemon_error", "", http, code);
    expect(streamFailure(new NativeClientError("invalid_request", ""))).toBe("update_app");
    expect(streamFailure(new NativeClientError("daemon_offline", ""))).toBe("daemon_offline");
    expect(streamFailure(new NativeClientError("host_missing", ""))).toBe("host_missing");
    expect(streamFailure(new NativeClientError("timeout", ""))).toBe("no_answer");
    expect(streamFailure(new NativeClientError("host_disconnected", ""))).toBe("no_answer");
    expect(streamFailure(daemon(409, "Conflict"))).toBe("install_ytdlp");
    expect(streamFailure(daemon(507, "InsufficientDiskSpace"))).toBe("no_space");
    expect(streamFailure(daemon(422, "InvalidUrl"))).toBe("refused");
    expect(streamFailure(daemon(400, "SsrfBlocked"))).toBe("failed");
    expect(streamFailure(new Error("x"))).toBe("failed");
  });

  it("asks an older host once and does not lose the connection", async () => {
    const sent: Record<string, unknown>[] = [];
    let answer: (msg: unknown) => void = () => {};
    const port: NativePortLike = {
      postMessage(msg) {
        sent.push(msg);
        // What every released host answers to an operation it does not know.
        queueMicrotask(() =>
          answer({ v: 1, rid: msg.rid, ok: false, error: { code: "invalid_request", message: "" } }),
        );
      },
      disconnect() {},
      onMessage: { addListener: (fn) => (answer = fn) },
      onDisconnect: { addListener() {} },
    };
    const client = new NativePortClient({ connect: () => port, getLastError: () => undefined });
    const failed = await client
      .request("enqueue_stream", enqueueStreamPayload({ url: "https://a.test/x.m3u8", consent: none }))
      .catch((e: unknown) => streamFailure(e));
    expect(failed).toBe("update_app");
    expect(sent.map((m) => m.op)).toEqual(["enqueue_stream"]);
    expect(client.isConnected()).toBe(true);
    expect(client.hasVersionMismatch()).toBe(false);
    client.disconnect();
  });
});
