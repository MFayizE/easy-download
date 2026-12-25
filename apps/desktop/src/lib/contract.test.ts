import { describe, expect, it } from "vitest";
import fixture from "./__fixtures__/dm-protocol-samples.json";
import { describeEvidence, explainCause } from "./slowness";
import type { DownloadDiagnostics, MediaRecipe } from "./types";

describe("dm-protocol <-> desktop contract fixture", () => {
  it("matches Rust-verified dm-protocol v1 shapes for health, stats, list, search, and events", () => {
    expect(fixture.health.api_version).toBe(1);
    expect(typeof fixture.health.portable).toBe("boolean");
    expect(fixture.health.supports_allowed_hosts).toBe(true);

    expect(typeof fixture.stats.global_bps).toBe("number");
    expect(typeof fixture.stats.active).toBe("number");
    expect(typeof fixture.stats.queued).toBe("number");
    expect(fixture.stats.counts_by_state.Completed).toBe(49996);

    const item = fixture.list.items[0];
    expect(item).toBeDefined();
    if (!item) return;
    expect(typeof item.id).toBe("string");
    expect(typeof item.original_url).toBe("string");
    expect(typeof item.downloaded_bytes).toBe("number");
    expect(typeof item.created_at).toBe("number");

    expect(typeof fixture.search.total_estimate).toBe("number");
    expect(typeof fixture.search.elapsed_ms).toBe("number");

    const types = fixture.events.map((e) => e.type);
    expect(types).toContain("ProgressBatch");
    expect(types).toContain("StateChanged");
    expect(types).toContain("RuleApplied");
    expect(types).toContain("QueueDrainedPowerAction");

    expect(fixture.detail.protocol).toBe("h2");
    expect(fixture.detail.motw_mechanism).toBe("Zone.Identifier");
    expect(fixture.stats.throttle_reason).toBe("schedule");
    expect(fixture.ruleTest.matched).toBe(true);
    expect(fixture.schedule.enabled).toBe(true);
    expect(fixture.sidecarStatus.name).toBe("ffmpeg");
    expect(fixture.sidecarUpdate.latest).toBe("2.9.10");
    expect(fixture.mediaInspect.drm_status).toBe("drm_unsupported");
    expect(fixture.postprocSettings.vault_configured.memory_only).toBe(true);
    expect(fixture.preview.mime_type).toBe("video/mp4");
    expect(fixture.stats.metered_status).toBe("metered");
    expect(fixture.recentFolders.folders).toHaveLength(2);
    // Every number that Rust can write has words in the "Why is this slow?" section.
    const diagnostics = fixture.diagnostics as DownloadDiagnostics;
    expect(explainCause(diagnostics)).toContain("speed limit");
    expect(describeEvidence(diagnostics)).toHaveLength(11);

    expect(item.queue).toBe("night");
    expect(item.extract).toBe(true);
    expect(types).toContain("ActionsChanged");
    expect(fixture.queues[0]?.schedule_start_hour).toBe(23);
    const recipes = fixture.mediaRecipes as MediaRecipe[];
    expect(recipes.map((recipe) => recipe.kind)).toEqual(["mp3", "mp4", "cut", "stop"]);
    expect(fixture.sidecarStatus.installing.total_bytes).toBe(82_800_000);
  });
});
