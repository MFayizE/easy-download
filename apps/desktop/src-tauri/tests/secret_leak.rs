//! Secret-leak guard: nothing a command can return to the WebView (serialized) or any `Debug`
//! formatting of shell state may contain the bearer token, `Authorization`, pipe names, or socket
//! paths.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::too_many_lines)]

mod common;

use std::sync::Arc;
use std::time::Duration;

use dm_ipc::IpcEndpoint;
use downdeck_desktop_lib::commands::{
    AdaptiveThrottleDto, AddUrlArgs, CancelArgs, CommandError, DeleteArgs, IdArgs,
    ListDownloadsArgs, ParseCurlArgs, RefreshArgs, RelinkArgs, RoutingRuleDto, RuleTestArgs,
    ScheduleConfigDto, SearchHistoryArgs, SettingsPatchDto, UpdateRuleArgs, VerifyArgs,
    add_url_impl, cancel_impl, create_rule_impl, delete_impl, diagnostics_impl, get_detail_impl,
    get_peers_impl, get_schedule_impl, get_settings_impl, health_impl, list_downloads_impl,
    list_rules_impl, parse_curl_impl, pause_all_impl, pause_impl, portable_status,
    recent_folders_impl, refresh_impl, relink_impl, resume_all_impl, search_history_impl,
    stats_impl, test_routing_rule_impl, update_rule_impl, update_schedule_impl,
    update_settings_impl, verify_impl,
};
use downdeck_desktop_lib::daemon::{ConnectionState, Supervisor, public_reason};
use downdeck_desktop_lib::state::PortableInfo;

use common::{SAMPLE_ID, start_mock};

fn assert_clean(haystack: &str, needles: &[String], what: &str) {
    for needle in needles {
        assert!(
            !needle.is_empty() && !haystack.contains(needle.as_str()),
            "{what} leaked `{needle}`: {haystack}"
        );
    }
}

#[tokio::test]
async fn no_token_authorization_pipe_or_socket_path_in_any_view_or_debug_output() {
    let mock = start_mock(true, 1).await;
    let token_hex = mock.token.expose_secret().to_owned();
    let endpoint = IpcEndpoint::from_app_dirs(&mock.dirs).unwrap();
    let endpoint_debug = format!("{endpoint:?}");
    let run_dir = mock.dirs.run_dir.to_string_lossy().into_owned();
    let root = mock.dir.path().to_string_lossy().into_owned();

    let mut needles = vec![
        token_hex.clone(),
        endpoint_debug.clone(),
        run_dir,
        root,
        "daemon.token".to_owned(),
        "daemon.sock".to_owned(),
        "Authorization".to_owned(),
        "authorization".to_owned(),
        "Bearer".to_owned(),
    ];
    #[cfg(windows)]
    needles.push(r"\\.\pipe".to_owned());
    // The raw pipe/socket name itself.
    match &endpoint {
        #[cfg(windows)]
        IpcEndpoint::NamedPipe(name) => needles.push(name.clone()),
        #[cfg(unix)]
        IpcEndpoint::UnixSocket(p) => needles.push(p.to_string_lossy().into_owned()),
    }

    let sup = Arc::new(Supervisor::new(
        mock.dirs.clone(),
        Arc::new(NeverSpawn),
        Duration::from_secs(2),
        Box::new(|_| {}),
    ));
    let state = sup.connect().await;
    assert!(matches!(state, ConnectionState::Connected { .. }));

    // Serialized outputs of every command that can return data to the WebView.
    let mut outputs: Vec<(&str, String)> = vec![
        ("connection state", serde_json::to_string(&state).unwrap()),
        (
            "health",
            serde_json::to_string(&health_impl(&sup).await.unwrap()).unwrap(),
        ),
        (
            "stats",
            serde_json::to_string(&stats_impl(&sup).await.unwrap()).unwrap(),
        ),
        (
            "search_history",
            serde_json::to_string(
                &search_history_impl(
                    &sup,
                    SearchHistoryArgs {
                        query: "ubuntu".into(),
                        presence: None,
                        limit: Some(25),
                        offset: Some(0),
                    },
                )
                .await
                .unwrap(),
            )
            .unwrap(),
        ),
        (
            "cancel",
            serde_json::to_string(
                &cancel_impl(
                    &sup,
                    CancelArgs {
                        id: SAMPLE_ID.into(),
                        delete_partial: Some(false),
                    },
                )
                .await
                .unwrap(),
            )
            .unwrap(),
        ),
        (
            "delete",
            serde_json::to_string(
                &delete_impl(
                    &sup,
                    DeleteArgs {
                        id: SAMPLE_ID.into(),
                        delete_file: Some(false),
                        trash: None,
                    },
                )
                .await
                .unwrap(),
            )
            .unwrap(),
        ),
        (
            "get_download_peers",
            serde_json::to_string(
                &get_peers_impl(
                    &sup,
                    IdArgs {
                        id: SAMPLE_ID.into(),
                    },
                )
                .await
                .unwrap(),
            )
            .unwrap(),
        ),
        (
            "get_download_diagnostics",
            serde_json::to_string(
                &diagnostics_impl(
                    &sup,
                    IdArgs {
                        id: SAMPLE_ID.into(),
                    },
                )
                .await
                .unwrap(),
            )
            .unwrap(),
        ),
        (
            "get_recent_folders",
            serde_json::to_string(&recent_folders_impl(&sup).await.unwrap()).unwrap(),
        ),
        (
            "parse_curl_command",
            serde_json::to_string(
                &parse_curl_impl(&ParseCurlArgs {
                    command: "curl https://example.com/a -H 'Referer: https://example.com/'"
                        .to_owned()
                        .into(),
                })
                .unwrap(),
            )
            .unwrap(),
        ),
        (
            "get_download_detail",
            serde_json::to_string(
                &get_detail_impl(
                    &sup,
                    IdArgs {
                        id: SAMPLE_ID.into(),
                    },
                )
                .await
                .unwrap(),
            )
            .unwrap(),
        ),
        (
            "verify_download",
            serde_json::to_string(
                &verify_impl(
                    &sup,
                    VerifyArgs {
                        id: SAMPLE_ID.into(),
                        algo: None,
                        expected_hex: None,
                        check_signature: false,
                    },
                )
                .await
                .unwrap(),
            )
            .unwrap(),
        ),
        (
            "refresh_download",
            serde_json::to_string(
                &refresh_impl(
                    &sup,
                    RefreshArgs {
                        id: SAMPLE_ID.into(),
                        new_url: "https://example.com/fresh.iso".into(),
                        referrer_url: None,
                    },
                )
                .await
                .unwrap(),
            )
            .unwrap(),
        ),
        (
            "relink_download",
            serde_json::to_string(
                &relink_impl(
                    &sup,
                    RelinkArgs {
                        id: SAMPLE_ID.into(),
                        new_path: "D:/Moved/big.iso".into(),
                        verify_blake3: Some(true),
                    },
                )
                .await
                .unwrap(),
            )
            .unwrap(),
        ),
        (
            "get_settings",
            serde_json::to_string(&get_settings_impl(&sup).await.unwrap()).unwrap(),
        ),
        (
            "update_settings",
            serde_json::to_string(
                &update_settings_impl(
                    &sup,
                    SettingsPatchDto {
                        global_max_bps: Some(Some(5_000_000)),
                        ..SettingsPatchDto::default()
                    },
                )
                .await
                .unwrap(),
            )
            .unwrap(),
        ),
        (
            "list_rules",
            serde_json::to_string(&list_rules_impl(&sup).await.unwrap()).unwrap(),
        ),
        (
            "create_rule",
            serde_json::to_string(
                &create_rule_impl(
                    &sup,
                    RoutingRuleDto {
                        id: None,
                        priority: 10,
                        enabled: true,
                        name: "ISOs".into(),
                        match_domain_glob: None,
                        match_mime_glob: None,
                        match_ext_glob: Some("iso".into()),
                        match_url_regex: None,
                        min_size_bytes: None,
                        max_size_bytes: None,
                        target_dir: "D:/ISOs".into(),
                        filename_template: "{name}.{ext}".into(),
                        category: "ISOs".into(),
                        priority_mode: dm_protocol::v1::PriorityMode::NormalSegmented,
                    },
                )
                .await
                .unwrap(),
            )
            .unwrap(),
        ),
        (
            "update_rule",
            serde_json::to_string(
                &update_rule_impl(
                    &sup,
                    UpdateRuleArgs {
                        id: "r1".into(),
                        rule: RoutingRuleDto {
                            id: Some("r1".into()),
                            priority: 5,
                            enabled: true,
                            name: "ISOs".into(),
                            match_domain_glob: None,
                            match_mime_glob: None,
                            match_ext_glob: Some("iso".into()),
                            match_url_regex: None,
                            min_size_bytes: None,
                            max_size_bytes: None,
                            target_dir: "D:/ISOs".into(),
                            filename_template: "{name}.{ext}".into(),
                            category: "ISOs".into(),
                            priority_mode: dm_protocol::v1::PriorityMode::NormalSegmented,
                        },
                    },
                )
                .await
                .unwrap(),
            )
            .unwrap(),
        ),
        (
            "test_routing_rule",
            serde_json::to_string(
                &test_routing_rule_impl(
                    &sup,
                    RuleTestArgs {
                        url: "https://example.com/ubuntu.iso".into(),
                        mime: None,
                        filename: Some("ubuntu.iso".into()),
                        size_bytes: Some(1000),
                        candidate_rule: None,
                    },
                )
                .await
                .unwrap(),
            )
            .unwrap(),
        ),
        (
            "get_schedule",
            serde_json::to_string(&get_schedule_impl(&sup).await.unwrap()).unwrap(),
        ),
        (
            "update_schedule",
            serde_json::to_string(
                &update_schedule_impl(
                    &sup,
                    ScheduleConfigDto {
                        enabled: false,
                        slots: vec![dm_protocol::v1::ScheduleSlot::Unlimited; 168],
                        adaptive: AdaptiveThrottleDto {
                            enabled: false,
                            spike_threshold_ms: 50,
                            min_floor_bps: 256 * 1024,
                            detect_fullscreen: false,
                        },
                    },
                )
                .await
                .unwrap(),
            )
            .unwrap(),
        ),
        (
            "ui_preferences",
            serde_json::to_string(
                &downdeck_desktop_lib::ui_state::UiStore::load(
                    mock.dir.path().join("ui-state.json"),
                )
                .preferences(),
            )
            .unwrap(),
        ),
        (
            "list",
            serde_json::to_string(
                &list_downloads_impl(&sup, ListDownloadsArgs::default())
                    .await
                    .unwrap(),
            )
            .unwrap(),
        ),
        (
            "add_url",
            serde_json::to_string(
                &add_url_impl(
                    &sup,
                    AddUrlArgs {
                        url: "https://example.com/a".into(),
                        dest_dir: None,
                        start_paused: None,
                        filename: None,
                        headers: Vec::new(),
                        expected_checksum: None,
                        allowed_hosts: None,
                        allow_private_network: None,
                        allow_plaintext_ftp: None,
                    },
                )
                .await
                .unwrap(),
            )
            .unwrap(),
        ),
        (
            "pause_all",
            serde_json::to_string(&pause_all_impl(&sup).await.unwrap()).unwrap(),
        ),
        (
            "resume_all",
            serde_json::to_string(&resume_all_impl(&sup).await.unwrap()).unwrap(),
        ),
        (
            "portable status",
            serde_json::to_string(&portable_status(
                &PortableInfo {
                    portable: true,
                    data_dir: Some("D:/x/data".into()),
                },
                &state,
                true,
            ))
            .unwrap(),
        ),
        (
            "update_check_view",
            serde_json::to_string(&downdeck_desktop_lib::updater::UpdateCheckView {
                current_version: "0.1.0".into(),
                latest_version: Some("0.2.0".into()),
                update_available: true,
                released_at: Some("2026-12-20T00:00:00Z".into()),
                notes: Some("Release notes".into()),
                sha256: Some("ab".repeat(32)),
                size_bytes: Some(5_000_000),
                key_status: "unconfigured",
                message: "A verified update is available.".into(),
            })
            .unwrap(),
        ),
    ];
    // Pure read-only native host status check (temp home dir, never mock.dir) must leak no secrets.
    let nh_home = tempfile::TempDir::new().unwrap();
    outputs.push((
        "native_host_status",
        serde_json::to_string(
            &downdeck_desktop_lib::commands::native_host_status_impl(
                Some(vec!["chrome".into()]),
                nh_home.path(),
                Some(nh_home.path()),
            )
            .unwrap(),
        )
        .unwrap(),
    ));

    // Error paths too (daemon 404, validation).
    let not_found = pause_impl(
        &sup,
        IdArgs {
            id: SAMPLE_ID.into(),
        },
    )
    .await;
    assert!(not_found.is_ok());
    let validation = pause_impl(&sup, IdArgs { id: "bad".into() })
        .await
        .unwrap_err();
    outputs.push((
        "validation error",
        serde_json::to_string(&validation).unwrap(),
    ));

    // Debug formatting of everything that holds credentials or endpoints.
    outputs.push(("Supervisor debug", format!("{sup:?}")));
    outputs.push(("Supervisor debug (pretty)", format!("{sup:#?}")));
    outputs.push(("ConnectionState debug", format!("{state:?}")));
    outputs.push(("IpcClient debug", format!("{:?}", sup.client().unwrap())));
    outputs.push(("CommandError debug", format!("{validation:?}")));

    for (what, text) in &outputs {
        // The IpcClient Debug intentionally shows `[REDACTED]` for the token but does print its
        // endpoint (a Rust-side-only type that is never serialized to the WebView); only the
        // token is asserted for it. Everything the WebView can receive is checked against all
        // needles.
        if *what == "IpcClient debug" {
            assert_clean(text, std::slice::from_ref(&token_hex), what);
            assert!(text.contains("[REDACTED]"), "{text}");
        } else {
            assert_clean(text, &needles, what);
        }
    }

    // Disconnected reasons built from the most revealing IPC errors stay generic.
    let reason = public_reason(&dm_ipc::IpcError::DaemonUnavailable(format!(
        "cannot read daemon token `{endpoint_debug}`"
    )));
    assert_clean(&reason, &needles, "public_reason");

    // Daemon-side error text surfaces only via CommandError::Api (message from the daemon, which
    // never contains secrets by construction); verify the error enum serializes without secrets.
    let err = CommandError::Api {
        status: 404,
        code: "NotFound".into(),
        message: "missing".into(),
        retryable: false,
    };
    assert_clean(&serde_json::to_string(&err).unwrap(), &needles, "api error");
    mock.stop();
}

struct NeverSpawn;
impl downdeck_desktop_lib::daemon::DaemonSpawner for NeverSpawn {
    fn spawn(
        &self,
        _dirs: &dm_platform::AppDirs,
    ) -> Result<(), downdeck_desktop_lib::daemon::SpawnError> {
        panic!("must adopt the running mock daemon, not spawn");
    }
}

#[test]
fn portable_status_flags_mode_mismatch_and_macos_caveat() {
    let portable = PortableInfo {
        portable: true,
        data_dir: Some("E:/usb/data".into()),
    };
    let standard = PortableInfo {
        portable: false,
        data_dir: None,
    };
    let connected = |p: bool| ConnectionState::Connected {
        daemon_version: "1".into(),
        portable: p,
    };

    let s = portable_status(&portable, &connected(true), true);
    assert!(s.portable && !s.mode_mismatch && s.webview_cache_caveat);
    assert!(s.caveat.as_deref().unwrap().contains("WKWebView"));

    let s = portable_status(&portable, &connected(true), false);
    assert!(!s.webview_cache_caveat && s.caveat.is_none());

    let s = portable_status(&portable, &connected(false), false);
    assert!(s.mode_mismatch && s.daemon_portable == Some(false));

    let s = portable_status(&standard, &ConnectionState::Starting, true);
    assert!(
        !s.portable && !s.mode_mismatch && s.daemon_portable.is_none() && !s.webview_cache_caveat
    );

    let json = serde_json::to_value(&s).unwrap();
    assert!(json.get("webviewCacheCaveat").is_some() && json.get("modeMismatch").is_some());
}

#[test]
fn m44_args_redact_secrets_and_responses_stay_clean() {
    use downdeck_desktop_lib::commands::{ExtractArgs, VaultSetArgs, take_armed_power_action};
    use std::sync::Mutex;

    let secret_sentinel = "vt_super_secret_token_987654321";
    let pw_sentinel = "archive_pw_super_secret_123456";

    let vault_args = VaultSetArgs {
        kind: "virustotal_api_key".to_owned(),
        secret: dm_protocol::Redacted::new(secret_sentinel.to_owned()),
        label: None,
    };
    let vault_dbg = format!("{vault_args:?}");
    assert!(!vault_dbg.contains(secret_sentinel), "{vault_dbg}");
    assert!(vault_dbg.contains("[REDACTED]"), "{vault_dbg}");

    let extract_args = ExtractArgs {
        id: SAMPLE_ID.to_owned(),
        password: Some(dm_protocol::Redacted::new(pw_sentinel.to_owned())),
        delete_archive: Some(false),
        media: None,
    };
    let extract_dbg = format!("{extract_args:?}");
    assert!(!extract_dbg.contains(pw_sentinel), "{extract_dbg}");
    assert!(extract_dbg.contains("[REDACTED]"), "{extract_dbg}");

    let pp_view = dm_protocol::v1::PostProcSettingsView {
        settings: dm_protocol::v1::PostProcSettingsDto::default(),
        vault_configured: dm_protocol::v1::VaultConfiguredView {
            virustotal_api_key: true,
            webhooks: vec!["discord".to_owned()],
            archive_passwords: vec!["default".to_owned()],
            s3_access_key: true,
            s3_secret_key: true,
            hf_token: true,
            github_token: true,
            ssh_private_key: true,
            ssh_passphrase: false,
            sftp_password: true,
            ftp_password: false,
            proxy_password: true,
            site_logins: vec!["https://example.com".to_owned()],
            memory_only: false,
        },
    };
    let pp_json = serde_json::to_string(&pp_view).unwrap();
    assert!(!pp_json.contains(secret_sentinel));
    assert!(!pp_json.contains(pw_sentinel));
    assert!(!pp_json.contains("Authorization"));

    // Power countdown one-shot arming guard: un-armed, mismatch, arm -> consume once -> refused.
    let slot = Mutex::new(None);
    assert!(matches!(
        take_armed_power_action(&slot, "shutdown"),
        Err(CommandError::Validation { .. })
    ));
    *slot.lock().unwrap() = Some(dm_protocol::v1::SessionPowerActionDto::Sleep);
    assert!(matches!(
        take_armed_power_action(&slot, "shutdown"),
        Err(CommandError::Validation { .. })
    ));
    assert_eq!(
        take_armed_power_action(&slot, "sleep").unwrap(),
        dm_platform::SystemPowerAction::Sleep
    );
    assert!(matches!(
        take_armed_power_action(&slot, "sleep"),
        Err(CommandError::Validation { .. })
    ));
}

/// `check_sidecar_update` and `rollback_sidecar`: a closed name, granted to the main window only.
#[test]
fn m72_sidecar_update_commands_are_narrow_and_main_window_only() {
    use downdeck_desktop_lib::commands::{
        SidecarNameArgs, validate_managed_sidecar_name, validate_sidecar_name,
    };

    for name in ["yt-dlp", "deno"] {
        assert_eq!(validate_managed_sidecar_name(name).unwrap(), name);
    }
    for name in [
        "node",
        "ffmpeg",
        "7z",
        "unrar",
        "",
        "YT-DLP",
        "deno/../x",
        "deno?x=1",
    ] {
        let refused = validate_managed_sidecar_name(name);
        assert!(
            matches!(refused, Err(CommandError::Validation { .. })),
            "{name}"
        );
    }
    assert!(validate_sidecar_name("node").is_ok());
    assert!(validate_sidecar_name("deno/install").is_err());
    let args = serde_json::from_str::<SidecarNameArgs>;
    assert!(args(r#"{"name":"deno"}"#).is_ok());
    assert!(args(r#"{"name":"deno","url":"https://evil.test/x"}"#).is_err());

    let main = include_str!("../capabilities/default.json");
    let basket = include_str!("../capabilities/drop-basket.json");
    for permission in ["allow-check-sidecar-update", "allow-rollback-sidecar"] {
        assert!(main.contains(permission), "{permission}");
        assert!(!basket.contains(permission), "{permission}");
    }
    assert!(!basket.contains("sidecar"));

    // What the commands return holds versions and sizes, never a token or a URL.
    let update = serde_json::to_value(dm_protocol::v1::SidecarUpdateDto {
        installed: Some("2.9.9".to_owned()),
        latest: "2.9.10".to_owned(),
        minimum: Some("2.8.1".to_owned()),
        update_available: true,
        download_bytes: 44_000_000,
    })
    .unwrap();
    let mut fields: Vec<_> = update.as_object().unwrap().keys().cloned().collect();
    fields.sort();
    assert_eq!(
        fields,
        [
            "download_bytes",
            "installed",
            "latest",
            "minimum",
            "update_available"
        ]
    );
}

#[test]
fn m54_all_11_vault_kinds_and_phase5_dtos_never_leak_secrets() {
    use downdeck_desktop_lib::commands::VaultSetArgs;
    let sentinel = "p5_super_secret_token_999888777";
    for kind in [
        "virustotal_api_key",
        "webhook",
        "archive_password",
        "s3_access_key",
        "s3_secret_key",
        "hf_token",
        "github_token",
        "ssh_private_key",
        "ssh_passphrase",
        "sftp_password",
        "ftp_password",
    ] {
        let args = VaultSetArgs {
            kind: kind.to_owned(),
            secret: dm_protocol::Redacted::new(sentinel.to_owned()),
            label: Some("lbl".to_owned()),
        };
        let dbg = format!("{args:?}");
        assert!(!dbg.contains(sentinel), "{kind} leaked secret in Debug");
        assert!(dbg.contains("[REDACTED]"));
    }

    let net_json = serde_json::to_string(&dm_protocol::v1::NetworkSettingsDto::default()).unwrap();
    let iface_json = serde_json::to_string(&dm_protocol::v1::NetworkInterfaceDto {
        name: "tun0".into(),
        friendly_name: "VPN".into(),
        index: 7,
        ipv6_index: 7,
        ips: vec!["10.8.0.2".into()],
        is_up: true,
        is_loopback: false,
    })
    .unwrap();
    let sftp_json = serde_json::to_string(&dm_protocol::v1::SftpApproveHostKeyResponse {
        host: "files.example.org".into(),
        port: 22,
        sha256_fingerprint: "SHA256:abc".into(),
    })
    .unwrap();
    for s in [net_json, iface_json, sftp_json] {
        assert!(!s.contains("Authorization"));
        assert!(!s.contains("Bearer"));
        assert!(!s.contains("daemon.token"));
        assert!(!s.contains(r"\\.\pipe"));
    }
}

/// `parse_curl_command`, `get_recent_folders` and `get_download_diagnostics`: closed arguments,
/// granted to the main window only, and no header value outside the field made for it.
#[test]
fn request_headers_reach_only_the_field_of_the_add_dialog() {
    let args = serde_json::from_value::<ParseCurlArgs>(serde_json::json!({
        "command": "curl 'https://example.com/a' -H 'Cookie: SENTINEL-1' --insecure -o a.iso",
    }))
    .unwrap();
    assert!(!format!("{args:?}").contains("SENTINEL"));
    let view = parse_curl_impl(&args).unwrap();
    assert!(!format!("{view:?}").contains("SENTINEL"));
    assert_eq!(
        serde_json::to_value(&view).unwrap(),
        serde_json::json!({
            "url": "https://example.com/a",
            "headers": [{ "name": "Cookie", "value": "SENTINEL-1" }],
            "filename": "a.iso",
            "warnings": ["`--insecure` is ignored: certificates are always checked."],
        })
    );

    for refused in [
        "curl https://example.com/a -H 'Host: SENTINEL-2'",
        "curl https://example.com/a -H 'Cookie: SENTINEL-3' --data SENTINEL-4",
        "curl https://user:SENTINEL-5@example.com/a",
        "wget https://example.com/SENTINEL-6",
    ] {
        let error = parse_curl_impl(&ParseCurlArgs {
            command: refused.to_owned().into(),
        })
        .unwrap_err();
        assert!(matches!(error, CommandError::Validation { .. }));
        let text = serde_json::to_string(&error).unwrap() + &format!("{error:?}");
        assert!(!text.contains("SENTINEL"), "{text}");
    }
    let extra = serde_json::json!({ "command": "curl https://a.test", "run": true });
    assert!(serde_json::from_value::<ParseCurlArgs>(extra).is_err());

    let main = include_str!("../capabilities/default.json");
    let basket = include_str!("../capabilities/drop-basket.json");
    for permission in [
        "allow-parse-curl-command",
        "allow-get-recent-folders",
        "allow-get-download-diagnostics",
    ] {
        assert!(main.contains(permission), "{permission}");
        assert!(!basket.contains(permission), "{permission}");
    }
}

#[tokio::test]
async fn headers_are_sent_to_the_daemon_and_never_returned() {
    let mock = start_mock(true, 1).await;
    let sup = Supervisor::new(
        mock.dirs.clone(),
        Arc::new(NeverSpawn),
        Duration::from_secs(2),
        Box::new(|_| {}),
    );
    sup.connect().await;
    let with = |headers: serde_json::Value| {
        serde_json::from_value::<AddUrlArgs>(serde_json::json!({
            "url": "https://example.com/a",
            "filename": "a.iso",
            "headers": headers,
        }))
        .unwrap()
    };

    let args = with(serde_json::json!([
        { "name": "Cookie", "value": "SENTINEL-1" },
        { "name": "Referer", "value": "https://example.com/" },
    ]));
    assert!(!format!("{args:?}").contains("SENTINEL"));
    let added = add_url_impl(&sup, args).await.unwrap();
    assert!(!serde_json::to_string(&added).unwrap().contains("SENTINEL"));
    let sent = mock.daemon.last_enqueued.lock().unwrap().take().unwrap();
    assert_eq!(sent.filename.as_deref(), Some("a.iso"));
    assert_eq!(sent.headers.len(), 2);
    assert_eq!(sent.headers["Cookie"].expose_secret(), "SENTINEL-1");

    for (name, value) in [
        ("Host", "SENTINEL"),
        ("content-length", "1"),
        ("Transfer-Encoding", "chunked"),
        ("Connection", "close"),
        ("Range", "bytes=0-1"),
        ("", "SENTINEL"),
        ("X Y", "SENTINEL"),
        ("X-A\r\nX-B", "SENTINEL"),
        ("X-A", "SENTINEL\r\nHost: b.test"),
        ("X-A", "SENTINEL\0"),
    ] {
        let args = with(serde_json::json!([{ "name": name, "value": value }]));
        let error = add_url_impl(&sup, args).await.unwrap_err();
        assert!(matches!(error, CommandError::Validation { .. }), "{name}");
        assert!(!format!("{error:?}").contains("SENTINEL"), "{error:?}");
    }
    for second in ["Accept", "accept"] {
        let twice = serde_json::json!([
            { "name": "Accept", "value": "a" },
            { "name": second, "value": "b" },
        ]);
        assert!(add_url_impl(&sup, with(twice)).await.is_err(), "{second}");
    }
    for filename in ["../a", "a/b", "C:\\a", "a:b", "..", " "] {
        let mut args = with(serde_json::json!([]));
        args.filename = Some(filename.to_owned());
        assert!(add_url_impl(&sup, args).await.is_err(), "{filename}");
    }
    assert!(mock.daemon.last_enqueued.lock().unwrap().is_none());
}

/// Task 4.4: the four commands of saved remotes are granted to the main window only, take closed
/// arguments, and never return or print the key of a remote.
#[tokio::test]
async fn remote_keys_go_one_way_and_a_handoff_never_assumes_consent() {
    use downdeck_desktop_lib::commands::{
        AddRemoteArgs, HandoffArgs, add_remote_impl, delete_remote_impl, handoff_impl,
        list_remotes_impl,
    };
    let mock = start_mock(true, 1).await;
    let sup = Supervisor::new(
        mock.dirs.clone(),
        Arc::new(NeverSpawn),
        Duration::from_secs(2),
        Box::new(|_| {}),
    );
    sup.connect().await;

    let add = serde_json::json!({
        "label": "nas", "url": "https://nas.example:8443", "apiKey": "SENTINEL-KEY",
    });
    let args = serde_json::from_value::<AddRemoteArgs>(add.clone()).unwrap();
    let mut seen = vec![format!("{args:?}")];
    let added = add_remote_impl(&sup, args).await.unwrap();
    let sent = mock.daemon.last_remote.lock().unwrap().take().unwrap();
    assert_eq!(sent.api_key.expose_secret(), "SENTINEL-KEY");
    let listed = list_remotes_impl(&sup).await.unwrap();
    assert_eq!(
        serde_json::to_value(&listed).unwrap(),
        serde_json::json!([{
            "id": SAMPLE_ID,
            "label": "nas",
            "url": "https://nas.example:8443",
            "pinSha256": "ab".repeat(32),
            "createdAt": 3,
        }])
    );
    seen.push(serde_json::to_string(&added).unwrap());
    for (field, value) in [
        ("insecure", serde_json::json!(true)),
        ("apiKey", serde_json::json!(["SENTINEL-KEY"])),
    ] {
        let mut wrong = add.clone();
        wrong[field] = value;
        let error = serde_json::from_value::<AddRemoteArgs>(wrong).unwrap_err();
        seen.push(error.to_string());
    }
    for text in &seen {
        assert!(!text.contains("SENTINEL"), "{text}");
    }

    let plain = serde_json::json!({ "id": SAMPLE_ID, "remoteId": SAMPLE_ID });
    let args: HandoffArgs = serde_json::from_value(plain.clone()).unwrap();
    let done = handoff_impl(&sup, args).await.unwrap();
    assert_eq!(done.withheld_headers, ["Cookie"]);
    let (_, sent) = mock.daemon.last_handoff.lock().unwrap().take().unwrap();
    assert!(!sent.send_headers, "off unless this request says so");
    let mut extra = plain;
    extra["allowPrivateNetwork"] = serde_json::json!(true);
    assert!(serde_json::from_value::<HandoffArgs>(extra).is_err());

    let id = |id: &str| IdArgs { id: id.to_owned() };
    delete_remote_impl(&sup, id(SAMPLE_ID)).await.unwrap();
    assert!(delete_remote_impl(&sup, id("../settings")).await.is_err());

    let main = include_str!("../capabilities/default.json");
    let basket = include_str!("../capabilities/drop-basket.json");
    for permission in [
        "allow-list-remotes",
        "allow-add-remote",
        "allow-delete-remote",
        "allow-handoff-download",
    ] {
        assert!(main.contains(permission), "{permission}");
        assert!(!basket.contains(permission), "{permission}");
    }
    assert!(!basket.contains("remote") && !basket.contains("handoff"));
}

/// Task 5.1: a file with a failed signature is refused in Rust, whatever the web view asks for and
/// whatever state the download reports.
#[test]
fn a_file_with_a_failed_signature_is_never_opened() {
    use dm_protocol::v1::{DownloadDetail, DownloadState, SignatureStatus};
    use downdeck_desktop_lib::commands::{CommandError, openable_path};

    let file = tempfile::NamedTempFile::new().unwrap();
    let path = file.path().to_string_lossy().into_owned();
    let detail = |state: DownloadState, signature: Option<&str>| -> DownloadDetail {
        let mut summary = serde_json::to_value(common::sample_summary()).unwrap();
        summary["state"] = serde_json::to_value(state).unwrap();
        summary["final_path"] = serde_json::json!(path);
        let mut json = serde_json::json!({
            "summary": summary, "accept_ranges": true, "segments": [],
        });
        if let Some(status) = signature {
            json["signature"] = serde_json::json!({ "status": status });
        }
        serde_json::from_value(json).unwrap()
    };
    for accepted in [
        None,
        Some("verified"),
        Some("not_verified"),
        Some("unsupported"),
    ] {
        let opened = openable_path(detail(DownloadState::Completed, accepted));
        assert_eq!(opened.unwrap(), path, "{accepted:?}");
    }
    let failed = detail(DownloadState::Completed, Some("failed"));
    assert_eq!(
        failed.signature.as_ref().unwrap().status,
        SignatureStatus::Failed
    );
    let Err(CommandError::Validation { message }) = openable_path(failed) else {
        panic!("opened");
    };
    assert!(message.contains("signature check"), "{message}");
    assert!(openable_path(detail(DownloadState::Failed, Some("failed"))).is_err());
    assert!(openable_path(detail(DownloadState::Failed, None)).is_err());

    // The only command that opens a download goes through that check.
    let source = include_str!("../src/commands.rs");
    let open_file = source.split("pub async fn open_file<").nth(1).unwrap();
    let body = open_file.split("\n}\n").next().unwrap();
    assert!(body.contains("openable_path(detail)?"), "{body}");
}

/// Tasks 5.1 and 5.2: the four commands are granted to the main window only, take closed
/// arguments, and a receipt never replaces a file.
#[tokio::test]
async fn keys_and_receipts_belong_to_the_main_window() {
    use downdeck_desktop_lib::commands::{
        AddSigningKeyArgs, CommandError, add_signing_key_impl, delete_signing_key_impl,
        export_receipt_impl, list_signing_keys_impl,
    };
    let mock = start_mock(true, 1).await;
    let sup = Supervisor::new(
        mock.dirs.clone(),
        Arc::new(NeverSpawn),
        Duration::from_secs(2),
        Box::new(|_| {}),
    );
    sup.connect().await;

    let add = serde_json::json!({ "name": "Publisher", "publicKey": "RW..." });
    let args = serde_json::from_value::<AddSigningKeyArgs>(add.clone()).unwrap();
    assert_eq!(
        add_signing_key_impl(&sup, args).await.unwrap().name,
        "Publisher"
    );
    let mut extra = add;
    extra["trusted"] = serde_json::json!(true);
    assert!(serde_json::from_value::<AddSigningKeyArgs>(extra).is_err());
    assert_eq!(list_signing_keys_impl(&sup).await.unwrap().len(), 1);
    let id = |id: &str| IdArgs { id: id.to_owned() };
    delete_signing_key_impl(&sup, id("E7620F1842B4E81F"))
        .await
        .unwrap();
    for bad in ["", "../remotes", "E7620F1842B4E81", "E7620F1842B4E81G"] {
        assert!(
            delete_signing_key_impl(&sup, id(bad)).await.is_err(),
            "{bad}"
        );
    }

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("big.iso.downdeck-receipt.json");
    export_receipt_impl(&sup, SAMPLE_ID, &path).await.unwrap();
    let written = std::fs::read_to_string(&path).unwrap();
    let receipt: dm_protocol::receipt::Receipt = serde_json::from_str(&written).unwrap();
    assert_eq!(receipt, common::sample_receipt());
    std::fs::write(&path, "mine").unwrap();
    let refused = export_receipt_impl(&sup, SAMPLE_ID, &path).await;
    assert!(matches!(refused, Err(CommandError::Validation { .. })));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "mine");

    let main = include_str!("../capabilities/default.json");
    let basket = include_str!("../capabilities/drop-basket.json");
    for permission in [
        "allow-list-signing-keys",
        "allow-add-signing-key",
        "allow-delete-signing-key",
        "allow-export-receipt",
    ] {
        assert!(main.contains(permission), "{permission}");
        assert!(!basket.contains(permission), "{permission}");
    }
    assert!(!basket.contains("signing") && !basket.contains("receipt"));
}

const M82_COMMANDS: [&str; 6] = [
    "get_app_info",
    "enqueue_torrent_file",
    "enqueue_metalink_file",
    "inspect_stream",
    "enqueue_stream",
    "verify_receipt_file",
];

/// M8.2: the web view cannot name a file or a folder to the new commands. It names a folder only by
/// its place among the folders that Rust gave it.
#[test]
fn the_new_commands_accept_no_path_from_the_web_view() {
    use downdeck_desktop_lib::commands::{
        EnqueueFileArgs, EnqueueStreamArgs, FolderChoice, InspectStreamArgs, VerifyReceiptArgs,
    };
    use serde_json::{from_value, json};

    for field in [
        "path",
        "file",
        "filePath",
        "receipt",
        "receiptPath",
        "destDir",
        "dest_dir",
        "folderPath",
        "xmlOrUrl",
        "magnetOrTorrentB64",
        "signer",
    ] {
        let only = json!({ field: "C:/SENTINEL/a.torrent" });
        assert!(
            from_value::<EnqueueFileArgs>(only.clone()).is_err(),
            "{field}"
        );
        assert!(from_value::<VerifyReceiptArgs>(only).is_err(), "{field}");
        let with_url = json!({ "url": "https://a.test/a.m3u8", field: "C:/SENTINEL" });
        assert!(
            from_value::<EnqueueStreamArgs>(with_url.clone()).is_err(),
            "{field}"
        );
        assert!(
            from_value::<InspectStreamArgs>(with_url).is_err(),
            "{field}"
        );
    }
    for refused in [
        json!("C:/SENTINEL"),
        json!({ "recent": "C:/SENTINEL" }),
        json!({ "recent": -1 }),
        json!({ "path": "C:/SENTINEL" }),
    ] {
        assert!(from_value::<EnqueueFileArgs>(json!({ "folder": refused })).is_err());
    }
    let args: EnqueueFileArgs = from_value(json!({ "folder": { "recent": 2 } })).unwrap();
    assert_eq!(args.folder, Some(FolderChoice::Recent(2)));
    let args: EnqueueFileArgs = from_value(json!({ "folder": "picked" })).unwrap();
    assert_eq!(args.folder, Some(FolderChoice::Picked));
    let args: VerifyReceiptArgs = from_value(json!({ "checkFile": true })).unwrap();
    assert_eq!(args.check_file, Some(true));

    let main = include_str!("../capabilities/default.json");
    let basket = include_str!("../capabilities/drop-basket.json");
    for command in M82_COMMANDS {
        let permission = format!("\"allow-{}\"", command.replace('_', "-"));
        assert!(main.contains(&permission), "{permission}");
        assert!(!basket.contains(&permission), "{permission}");
    }
    // The basket may move its own window, and gets nothing else of the window interface.
    let windows: Vec<&str> = basket
        .lines()
        .filter(|l| l.contains("core:window"))
        .collect();
    assert_eq!(windows.len(), 1);
    assert!(windows[0].contains("\"core:window:allow-start-dragging\""));
    assert!(!main.contains("core:window"));
}

/// M8.2: only a folder that Rust offered has a place, and an old place is not taken over by
/// another folder without a new answer from Rust.
#[test]
fn a_folder_choice_resolves_only_to_a_folder_that_rust_offered() {
    use downdeck_desktop_lib::commands::FolderChoice::{Picked, Recent};
    use downdeck_desktop_lib::state::AppState;
    use downdeck_desktop_lib::ui_state::UiStore;

    let (dir, dirs) = common::fresh_dirs();
    let sup = Supervisor::new(
        dirs.clone(),
        Arc::new(NeverSpawn),
        Duration::from_secs(2),
        Box::new(|_| {}),
    );
    let state = AppState::new(
        Arc::new(sup),
        PortableInfo::from_dirs(&dirs),
        UiStore::load(dir.path().join("ui-state.json")),
        Vec::new(),
    );
    assert_eq!(state.offered_folder(Picked), None);
    assert_eq!(state.offered_folder(Recent(0)), None);
    state.offer_recent_folders(&["D:/A".to_owned(), "D:/B".to_owned()]);
    state.offer_picked_folder("D:/C");
    assert_eq!(state.offered_folder(Recent(1)).as_deref(), Some("D:/B"));
    assert_eq!(state.offered_folder(Recent(2)), None);
    assert_eq!(state.offered_folder(Recent(usize::MAX)), None);
    assert_eq!(state.offered_folder(Picked).as_deref(), Some("D:/C"));
    state.offer_recent_folders(&[]);
    assert_eq!(state.offered_folder(Recent(0)), None);
}

/// M8.2: header values of a stream go to the daemon and nowhere else, and bad input never reaches
/// the daemon.
#[tokio::test]
async fn stream_commands_send_headers_one_way_and_check_their_input() {
    use downdeck_desktop_lib::commands::{
        EnqueueStreamArgs, InspectStreamArgs, enqueue_stream_impl, inspect_stream_impl,
    };
    use serde_json::{from_value, json};

    let mock = start_mock(true, 1).await;
    let sup = Supervisor::new(
        mock.dirs.clone(),
        Arc::new(NeverSpawn),
        Duration::from_secs(2),
        Box::new(|_| {}),
    );
    sup.connect().await;
    let request = json!({
        "url": "https://media.example/live.m3u8",
        "headers": [{ "name": "Cookie", "value": "SENTINEL-1" }],
    });

    let args: InspectStreamArgs = from_value(request.clone()).unwrap();
    assert!(!format!("{args:?}").contains("SENTINEL"));
    let found = inspect_stream_impl(&sup, args).await.unwrap();
    assert_eq!(
        serde_json::to_value(&found).unwrap(),
        json!({
            "supported": true, "reason": null, "drmProtected": false, "kind": "hls",
            "variants": [{ "id": 3, "width": 1280, "height": 720, "bandwidth": 2_000_000,
                "codecs": null, "supported": true }],
            "audio": [{ "id": 1, "name": "English", "language": "en", "default": true }],
            "durationMs": 60_000, "estimatedBytes": null,
        })
    );
    let sent = mock.daemon.last_inspected.lock().unwrap().take().unwrap();
    assert_eq!(sent.headers["Cookie"].expose_secret(), "SENTINEL-1");
    assert!(!sent.allow_private_network);

    let mut choice = request.clone();
    choice["variantId"] = json!(3);
    choice["audioId"] = json!(1);
    choice["filename"] = json!("live.mp4");
    let args: EnqueueStreamArgs = from_value(choice).unwrap();
    assert!(!format!("{args:?}").contains("SENTINEL"));
    let added = enqueue_stream_impl(&sup, args, Some("D:/Video".to_owned()))
        .await
        .unwrap();
    assert!(!serde_json::to_string(&added).unwrap().contains("SENTINEL"));
    let sent = mock.daemon.last_stream.lock().unwrap().take().unwrap();
    assert_eq!((sent.variant_id, sent.audio_id), (Some(3), Some(1)));
    assert_eq!(sent.dest_dir.as_deref(), Some("D:/Video"));
    assert_eq!(sent.headers["Cookie"].expose_secret(), "SENTINEL-1");
    assert!(!sent.start_paused && !sent.allow_private_network);

    for (field, value) in [
        ("url", json!("file:///etc/passwd")),
        ("url", json!("https://media.example/ a")),
        ("url", json!("")),
        ("headers", json!([{ "name": "Host", "value": "SENTINEL" }])),
        (
            "headers",
            json!([{ "name": "X-A", "value": "SENTINEL\r\nHost: b.test" }]),
        ),
    ] {
        let mut wrong = request.clone();
        wrong[field] = value;
        let inspect = inspect_stream_impl(&sup, from_value(wrong.clone()).unwrap())
            .await
            .unwrap_err();
        let enqueue = enqueue_stream_impl(&sup, from_value(wrong.clone()).unwrap(), None)
            .await
            .unwrap_err();
        for error in [inspect, enqueue] {
            assert!(matches!(error, CommandError::Validation { .. }), "{wrong}");
            assert!(!format!("{error:?}").contains("SENTINEL"), "{error:?}");
        }
    }
    let mut wrong = request;
    wrong["filename"] = json!("../a.mp4");
    let refused = enqueue_stream_impl(&sup, from_value(wrong).unwrap(), None).await;
    assert!(matches!(refused, Err(CommandError::Validation { .. })));
    assert!(mock.daemon.last_inspected.lock().unwrap().is_none());
    assert!(mock.daemon.last_stream.lock().unwrap().is_none());
}

/// M8.2: a chosen file is sent as its content, never as its path, and a refusal names no path.
#[tokio::test]
async fn chosen_torrent_and_metalink_files_are_sent_as_content() {
    use downdeck_desktop_lib::commands::{enqueue_metalink_file_impl, enqueue_torrent_file_impl};

    let mock = start_mock(true, 1).await;
    let sup = Supervisor::new(
        mock.dirs.clone(),
        Arc::new(NeverSpawn),
        Duration::from_secs(2),
        Box::new(|_| {}),
    );
    sup.connect().await;
    let dir = tempfile::tempdir().unwrap();
    let write = |name: &str, content: &[u8]| {
        let path = dir.path().join(name);
        std::fs::write(&path, content).unwrap();
        path
    };

    let torrent = write("SENTINEL.torrent", b"d4:infod4:name1:aee");
    enqueue_torrent_file_impl(&sup, torrent, Some("D:/T".to_owned()))
        .await
        .unwrap();
    let sent = mock.daemon.last_torrent.lock().unwrap().take().unwrap();
    assert_eq!(sent.magnet_or_torrent_b64, "ZDQ6aW5mb2Q0Om5hbWUxOmFlZQ==");
    assert_eq!(sent.dest_dir.as_deref(), Some("D:/T"));
    assert!(!sent.allow_lan_peers && !sent.allow_private_network);

    let metalink = write("SENTINEL.meta4", "\u{feff}<metalink/>".as_bytes());
    enqueue_metalink_file_impl(&sup, metalink, None)
        .await
        .unwrap();
    let sent = mock.daemon.last_metalink.lock().unwrap().take().unwrap();
    assert_eq!(sent.xml_or_url, "<metalink/>");

    let mut errors = Vec::new();
    let big = write("SENTINEL-big.torrent", &vec![b'a'; 18 * 1024 * 1024 + 1]);
    errors.push(
        enqueue_torrent_file_impl(&sup, big, None)
            .await
            .unwrap_err(),
    );
    let named = write("SENTINEL.exe", b"MZ");
    errors.push(
        enqueue_torrent_file_impl(&sup, named, None)
            .await
            .unwrap_err(),
    );
    let mut big = b"<metalink>".to_vec();
    big.resize(1_048_577, b' ');
    for (name, content) in [
        ("SENTINEL-big.metalink", big),
        (
            "SENTINEL-url.metalink",
            b"http://127.0.0.1/a.metalink".to_vec(),
        ),
        ("SENTINEL-bytes.metalink", vec![b'<', 0xff]),
        ("SENTINEL-empty.metalink", Vec::new()),
    ] {
        let path = write(name, &content);
        errors.push(
            enqueue_metalink_file_impl(&sup, path, None)
                .await
                .unwrap_err(),
        );
    }
    for error in errors {
        assert!(
            matches!(error, CommandError::Validation { .. }),
            "{error:?}"
        );
        assert!(!format!("{error:?}").contains("SENTINEL"), "{error:?}");
    }
    assert!(mock.daemon.last_torrent.lock().unwrap().is_none());
    assert!(mock.daemon.last_metalink.lock().unwrap().is_none());
}

/// M8.2: a checksum and a host list are checked here and forwarded unchanged in meaning.
#[tokio::test]
async fn checksum_and_hosts_reach_the_daemon_only_when_valid() {
    use serde_json::{from_value, json};

    let mock = start_mock(true, 1).await;
    let sup = Supervisor::new(
        mock.dirs.clone(),
        Arc::new(NeverSpawn),
        Duration::from_secs(2),
        Box::new(|_| {}),
    );
    sup.connect().await;
    let with = |field: &str, value: serde_json::Value| -> AddUrlArgs {
        let mut args = json!({ "url": "https://example.com/a" });
        args[field] = value;
        from_value(args).unwrap()
    };

    let sum = json!({ "algo": "sha256", "hex": format!(" {} ", "AB".repeat(32)) });
    add_url_impl(&sup, with("expectedChecksum", sum))
        .await
        .unwrap();
    let sent = mock.daemon.last_enqueued.lock().unwrap().take().unwrap();
    assert_eq!(sent.expected_checksum.unwrap().hex, "ab".repeat(32));
    assert_eq!(sent.allowed_hosts, None);
    let hosts = json!(["CDN.Example.com", "example.com"]);
    add_url_impl(&sup, with("allowedHosts", hosts))
        .await
        .unwrap();
    let sent = mock.daemon.last_enqueued.lock().unwrap().take().unwrap();
    assert_eq!(
        sent.allowed_hosts.unwrap(),
        ["cdn.example.com", "example.com"]
    );

    for (field, value) in [
        ("expectedChecksum", json!({ "algo": "sha256", "hex": "ab" })),
        (
            "expectedChecksum",
            json!({ "algo": "md5", "hex": "z".repeat(32) }),
        ),
        ("allowedHosts", json!([])),
        ("allowedHosts", json!(["https://example.com"])),
        ("allowedHosts", json!(["*.example.com"])),
        ("allowedHosts", json!(vec!["example.com"; 17])),
    ] {
        let refused = add_url_impl(&sup, with(field, value.clone())).await;
        assert!(
            matches!(refused, Err(CommandError::Validation { .. })),
            "{value}"
        );
    }
    assert!(mock.daemon.last_enqueued.lock().unwrap().is_none());
    let unknown =
        json!({ "url": "https://a.test", "expectedChecksum": { "algo": "crc32", "hex": "" } });
    assert!(from_value::<AddUrlArgs>(unknown).is_err());
}

/// M8.2: versions and platform only, also without a daemon.
#[tokio::test]
async fn app_info_holds_versions_and_no_location() {
    use downdeck_desktop_lib::commands::app_info_impl;

    let mock = start_mock(true, 1).await;
    let sup = Supervisor::new(
        mock.dirs.clone(),
        Arc::new(NeverSpawn),
        Duration::from_secs(2),
        Box::new(|_| {}),
    );
    let info = serde_json::to_value(app_info_impl(&sup, true).await).unwrap();
    assert_eq!(info["daemonVersion"], serde_json::Value::Null);
    sup.connect().await;
    let info = serde_json::to_value(app_info_impl(&sup, true).await).unwrap();
    assert_eq!(
        info,
        serde_json::json!({
            "desktopVersion": env!("CARGO_PKG_VERSION"),
            "daemonVersion": env!("CARGO_PKG_VERSION"),
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "portable": true,
        })
    );
}
