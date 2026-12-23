//! `downdeck why <ID>`: the daemon's diagnosis in plain words.

use std::fmt::Write as _;

use dm_cli::tui::sanitize::sanitize_terminal_text as clean;
use dm_protocol::v1::{DownloadDiagnostics, DownloadState, SlowAction, SlowCause, SlowEvidence};

/// The report: the cause, what the daemon measured, and what the user can do.
pub fn report(found: &DownloadDiagnostics) -> String {
    let mut text = cause(found);
    let measured = measured(&found.evidence);
    if !measured.is_empty() {
        let _ = write!(text, "\n  Measured: {}", measured.join(", "));
    }
    if let Some(action) = found.action {
        let _ = write!(text, "\n  You can: {}", advice(action, &found.id));
    }
    text
}

fn cause(found: &DownloadDiagnostics) -> String {
    let seen = &found.evidence;
    let limit = seen.limit_bps.map(rate).unwrap_or_default();
    match found.cause {
        SlowCause::UserSpeedLimit => format!("Your speed limit of {limit} holds it back."),
        SlowCause::ScheduleSpeedLimit if seen.limit_bps == Some(0) => {
            "Your schedule pauses downloads at this hour.".to_owned()
        }
        SlowCause::ScheduleSpeedLimit => {
            format!("Your schedule limits downloads to {limit} at this hour.")
        }
        SlowCause::RttBufferbloat => {
            format!("Your connection became slow to respond, so the adaptive limit is {limit} now.")
        }
        SlowCause::ServerPerConnCap => "The server limits the speed of each connection.".to_owned(),
        SlowCause::ServerThrottling => {
            "The server asks for fewer requests and makes the download wait.".to_owned()
        }
        SlowCause::DiskBackpressure => "Your disk is slower than the connection.".to_owned(),
        SlowCause::MeteredPaused => {
            "It waits because the current connection is metered.".to_owned()
        }
        SlowCause::Retries => "The connection fails repeatedly and has to be retried.".to_owned(),
        SlowCause::LowPeerCount => "Few peers have this torrent now.".to_owned(),
        SlowCause::NotSlow => {
            "Nothing in Downdeck holds it back; the network sets its speed.".to_owned()
        }
        SlowCause::Unknown if found.state == DownloadState::Running => {
            "Unknown: no cause stands out. Try again in a few seconds.".to_owned()
        }
        SlowCause::Unknown => "Unknown: the download is not transferring now.".to_owned(),
    }
}

fn advice(action: SlowAction, id: &str) -> String {
    match action {
        SlowAction::ChangeSpeedLimit => "change the speed limit in the settings.".to_owned(),
        SlowAction::ChangeSchedule => "change the schedule in the settings.".to_owned(),
        SlowAction::ResumeAnyway => {
            format!("run `downdeck resume {}` to download anyway.", clean(id))
        }
        SlowAction::WaitForServer => "wait; it continues by itself.".to_owned(),
        SlowAction::UseFasterDisk => "choose a folder on a faster disk.".to_owned(),
    }
}

fn measured(seen: &SlowEvidence) -> Vec<String> {
    let mut parts = Vec::new();
    if let Some(speed) = seen.speed_bps {
        parts.push(rate(speed));
    }
    if let (Some(active), Some(most)) = (seen.connections, seen.max_connections) {
        parts.push(format!("{active} of {most} connections"));
    }
    if let Some(each) = seen.bps_per_connection {
        parts.push(format!("{} each", rate(each)));
    }
    for (share, what) in [
        (seen.network_wait_pct, "network"),
        (seen.limit_wait_pct, "speed limit"),
        (seen.disk_wait_pct, "disk"),
    ] {
        if let Some(share) = share.filter(|share| *share > 0) {
            parts.push(format!("{share}% waiting for the {what}"));
        }
    }
    if let (Some(now), Some(best)) = (seen.latency_ms, seen.best_latency_ms) {
        parts.push(format!("response time {now} ms (best {best} ms)"));
    }
    if let Some(status) = seen.http_status {
        parts.push(format!("HTTP {status}"));
    }
    if let Some(seconds) = seen.retry_in_secs {
        parts.push(format!("next attempt in {seconds} s"));
    }
    if let Some(retries) = seen.retries {
        parts.push(format!("{retries} retries"));
    }
    if let Some(peers) = seen.peers {
        parts.push(format!("{peers} peers"));
    }
    parts
}

/// Bytes per second with a binary unit and one decimal.
fn rate(bps: u64) -> String {
    let (unit, name) = match bps {
        0..1024 => return format!("{bps} B/s"),
        1024..1_048_576 => (1024, "KiB/s"),
        _ => (1_048_576, "MiB/s"),
    };
    let tenths = bps.saturating_mul(10) / unit;
    match tenths % 10 {
        0 => format!("{} {name}", tenths / 10),
        rest => format!("{}.{rest} {name}", tenths / 10),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(cause: SlowCause, action: Option<SlowAction>) -> DownloadDiagnostics {
        DownloadDiagnostics {
            id: "abc".to_owned(),
            state: DownloadState::Running,
            cause,
            action,
            evidence: SlowEvidence {
                speed_bps: Some(524_288),
                limit_bps: Some(524_288),
                limit_wait_pct: Some(97),
                connections: Some(4),
                max_connections: Some(4),
                ..SlowEvidence::default()
            },
        }
    }

    #[test]
    fn a_cause_is_explained_with_numbers_and_one_action() {
        let text = report(&found(
            SlowCause::UserSpeedLimit,
            Some(SlowAction::ChangeSpeedLimit),
        ));
        for part in [
            "limit of 512 KiB/s",
            "97% waiting",
            "4 of 4 connections",
            "You can: change",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
        assert_eq!(rate(1_572_864), "1.5 MiB/s");
    }

    #[test]
    fn unknown_says_so_and_suggests_no_setting() {
        let text = report(&found(SlowCause::Unknown, None));
        assert!(text.starts_with("Unknown"));
        assert!(!text.contains("You can"));
    }
}
