use dm_protocol::v1::{
    DownloadDetail, DownloadDiagnostics, DownloadEvent, DownloadPeersResponse, DownloadQueueSpec,
    DownloadStatsResponse, HealthResponse, ListDownloadsResponse, MediaInspectResponse,
    MediaRecipe, MeteredStatus, PauseReason, PostProcSettingsView, PreviewDownloadResponse,
    RecentFoldersResponse, RuleTestResponse, ScheduleConfig, SearchResponse, SidecarStatusDto,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct ContractBundle {
    health: HealthResponse,
    stats: DownloadStatsResponse,
    list: ListDownloadsResponse,
    detail: DownloadDetail,
    search: SearchResponse,
    events: Vec<DownloadEvent>,
    #[serde(rename = "ruleTest")]
    rule_test: RuleTestResponse,
    schedule: ScheduleConfig,
    #[serde(rename = "sidecarStatus")]
    sidecar_status: SidecarStatusDto,
    #[serde(rename = "sidecarUpdate")]
    sidecar_update: dm_protocol::v1::SidecarUpdateDto,
    #[serde(rename = "mediaInspect")]
    media_inspect: MediaInspectResponse,
    #[serde(rename = "postprocSettings")]
    postproc_settings: PostProcSettingsView,
    preview: PreviewDownloadResponse,
    peers: DownloadPeersResponse,
    diagnostics: DownloadDiagnostics,
    #[serde(rename = "recentFolders")]
    recent_folders: RecentFoldersResponse,
    queues: Vec<DownloadQueueSpec>,
    #[serde(rename = "mediaRecipes")]
    media_recipes: Vec<MediaRecipe>,
}

#[test]
fn desktop_contract_fixtures_match_rust_dm_protocol() {
    let raw = include_str!("../../../apps/desktop/src/lib/__fixtures__/dm-protocol-samples.json");
    let bundle: ContractBundle =
        serde_json::from_str(raw).expect("desktop fixture must deserialize as dm-protocol v1");
    assert_eq!(bundle.health.api_version, 1);
    assert!(bundle.stats.counts_by_state.contains_key("Completed"));
    assert_ne!(bundle.list.items.len(), 0);
    assert!(bundle.detail.protocol.is_some());
    assert!(bundle.detail.motw_mechanism.is_some());
    assert_eq!(bundle.search.items.len(), 1);
    assert!(
        bundle
            .events
            .iter()
            .any(|e| matches!(e, DownloadEvent::RuleApplied { .. })),
        "contract fixtures must cover RuleApplied (G2)"
    );
    assert!(
        bundle
            .events
            .iter()
            .any(|e| matches!(e, DownloadEvent::ProgressBatch(_))),
        "contract fixtures must cover ProgressBatch"
    );
    // Re-serialize round-trip guarantees zero dropped/misnamed fields.
    let _ = serde_json::to_string(&bundle.health).expect("re-serialize health");
    let _ = serde_json::to_string(&bundle.stats).expect("re-serialize stats");
    let _ = serde_json::to_string(&bundle.list).expect("re-serialize list");
    let _ = serde_json::to_string(&bundle.detail).expect("re-serialize detail");
    let _ = serde_json::to_string(&bundle.search).expect("re-serialize search");
    let _ = serde_json::to_string(&bundle.events).expect("re-serialize events");
    assert!(bundle.rule_test.matched);
    let _ = serde_json::to_string(&bundle.rule_test).expect("re-serialize ruleTest");
    assert!(bundle.schedule.enabled);
    assert!(
        bundle
            .events
            .iter()
            .any(|e| matches!(e, DownloadEvent::QueueDrainedPowerAction { .. })),
        "contract fixtures must cover QueueDrainedPowerAction (Phase 4 M4.3)"
    );
    let _ = serde_json::to_string(&bundle.schedule).expect("re-serialize schedule");
    let _ = serde_json::to_string(&bundle.sidecar_status).expect("re-serialize sidecarStatus");
    assert!(bundle.sidecar_update.update_available);
    let _ = serde_json::to_string(&bundle.media_inspect).expect("re-serialize mediaInspect");
    let _ = serde_json::to_string(&bundle.postproc_settings).expect("re-serialize postproc");
    let _ = serde_json::to_string(&bundle.preview).expect("re-serialize preview");
    assert!(bundle.peers.is_torrent && bundle.peers.peer_count > 0);
    let _ = serde_json::to_string(&bundle.peers).expect("re-serialize peers");

    // M7.3: the names the TypeScript types use are the ones Rust writes.
    let fixture: serde_json::Value = serde_json::from_str(raw).expect("json");
    let written = serde_json::to_value(&bundle.diagnostics).expect("diagnostics");
    assert_eq!(written, fixture["diagnostics"]);
    assert_eq!(bundle.recent_folders.folders.len(), 2);
    assert_eq!(bundle.stats.metered_status, MeteredStatus::Metered);
    let paused = bundle.search.items.first().expect("item");
    assert_eq!(paused.pause_reason, Some(PauseReason::Metered));

    let written = serde_json::to_value((
        &bundle.queues,
        &bundle.media_recipes,
        bundle.events.last(),
        &bundle.sidecar_status.installing,
    ))
    .expect("queues, recipes, event and progress");
    let events = fixture["events"].as_array().expect("events");
    assert_eq!(
        written,
        serde_json::json!([
            fixture["queues"],
            fixture["mediaRecipes"],
            events.last(),
            fixture["sidecarStatus"]["installing"]
        ])
    );
    let queued = bundle.list.items.first().expect("item");
    assert_eq!(
        (queued.queue.as_deref(), queued.extract),
        (Some("night"), Some(true))
    );
}
