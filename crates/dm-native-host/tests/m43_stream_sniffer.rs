use dm_native_host::protocol::{
    ErrorCode, MAX_STREAM_SNIFFER_ITEMS, Request, Source, parse_request, validate_inspect_stream,
};

#[test]
fn stream_sniffer_enqueue_limits_to_50_items() {
    let make_items = |n: usize| -> String {
        (0..n)
            .map(|i| {
                format!(
                    r#"{{"url":"https://cdn.example/s{i}.m3u8","referrer":null,"title":null,"filename_hint":null,"size_hint":null,"mime_hint":null,"headers":null,"consent":{{"cookies":false,"authorization":false}}}}"#
                )
            })
            .collect::<Vec<_>>()
            .join(",")
    };
    let ok_json = format!(
        r#"{{"v":1,"rid":1,"op":"enqueue","source":"stream_sniffer","start_paused":false,"items":[{}]}}"#,
        make_items(MAX_STREAM_SNIFFER_ITEMS)
    );
    let parsed = parse_request(ok_json.as_bytes()).expect("50 items allowed");
    assert!(matches!(
        parsed,
        Request::Enqueue {
            source: Source::StreamSniffer,
            ..
        }
    ));

    let too_many_json = format!(
        r#"{{"v":1,"rid":2,"op":"enqueue","source":"stream_sniffer","start_paused":false,"items":[{}]}}"#,
        make_items(MAX_STREAM_SNIFFER_ITEMS + 1)
    );
    assert_eq!(
        parse_request(too_many_json.as_bytes())
            .expect_err("51 items must fail")
            .code,
        ErrorCode::TooManyItems
    );
}

#[test]
fn inspect_stream_validates_url_ssrf_and_referrer() {
    let raw = r#"{"v":1,"rid":9,"op":"inspect_stream","url":"https://cdn.example/master.m3u8","referrer":"https://example.com/watch","headers":{"Cookie":"a=1"},"consent":{"cookies":false,"authorization":false}}"#;
    let parsed = parse_request(raw.as_bytes()).expect("parse inspect_stream");
    let Request::InspectStream {
        url,
        referrer,
        headers,
        consent,
        ..
    } = parsed
    else {
        panic!("expected InspectStream");
    };
    let valid =
        validate_inspect_stream(&url, referrer.as_deref(), headers.as_ref(), consent).expect("ok");
    assert!(
        !valid.headers.contains_key("Cookie"),
        "unconsented Cookie dropped"
    );

    // Host-side sanitizer rejects non-HTTP(S) schemes; connect-time loopback SSRF
    // is enforced fail-closed by `dm-net` (`allow_private_network = false`).
    assert!(
        validate_inspect_stream("file:///etc/passwd", None, None, consent).is_err(),
        "file:// scheme must be rejected"
    );
    assert!(
        validate_inspect_stream(
            "https://cdn.example/master.m3u8",
            Some("javascript:alert(1)"),
            None,
            consent
        )
        .is_err(),
        "javascript: referrer must be rejected"
    );
}
