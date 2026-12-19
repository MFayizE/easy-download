#![no_main]

use dm_protocol::v1::{
    CancelRequest, DownloadEvent, EnqueueRequest, RefreshRequest, RelinkRequest, ResumeRequest,
    RoutingRuleSpec, SettingsPatch, VerifyRequest,
};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = serde_json::from_slice::<EnqueueRequest>(data);
    let _ = serde_json::from_slice::<ResumeRequest>(data);
    let _ = serde_json::from_slice::<CancelRequest>(data);
    let _ = serde_json::from_slice::<RefreshRequest>(data);
    let _ = serde_json::from_slice::<RelinkRequest>(data);
    let _ = serde_json::from_slice::<VerifyRequest>(data);
    let _ = serde_json::from_slice::<SettingsPatch>(data);
    let _ = serde_json::from_slice::<RoutingRuleSpec>(data);
    let _ = serde_json::from_slice::<DownloadEvent>(data);
});
