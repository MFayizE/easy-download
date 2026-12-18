#![forbid(unsafe_code)]

//! Thin command-line client binary (`ezdl`, wired in Milestone 1.6).

fn main() {
    let _ = (
        dm_ipc::dm_protocol::API_VERSION,
        dm_platform::FAT32_MAX_FILE_SIZE,
    );
    eprintln!(
        "ezdl {} (Milestone 1.1 workspace stub; CLI commands arrive in Milestone 1.6)",
        env!("CARGO_PKG_VERSION")
    );
}
