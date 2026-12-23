//! The `Metered` property of NetworkManager, read over D-Bus with the `zbus` the secret store
//! already uses. The property is read each time instead of watched: see spike S7.7 in
//! `docs/benchmarks/phase-7-native-media-baseline.md`.

use zbus::proxy::CacheProperties;

use super::{ConnectionCost, MeteredError};

const SERVICE: &str = "org.freedesktop.NetworkManager";
const PATH: &str = "/org/freedesktop/NetworkManager";

/// One bus connection, opened by the first question and again after a failure.
#[derive(Debug, Default)]
pub(super) struct Monitor {
    bus: tokio::sync::Mutex<Option<zbus::Connection>>,
    /// Another bus than the system's, for tests.
    address: Option<String>,
}

impl Monitor {
    pub(super) async fn query(&self) -> Result<ConnectionCost, MeteredError> {
        let mut bus = self.bus.lock().await;
        // Taken out, so that a failed or timed-out question drops the connection it used.
        let connection = match bus.take() {
            Some(connection) => connection,
            None => self.connect().await.map_err(unavailable)?,
        };
        let value = read(&connection).await.map_err(unavailable)?;
        *bus = Some(connection);
        classify(value)
    }

    async fn connect(&self) -> zbus::Result<zbus::Connection> {
        match self.address.as_deref() {
            Some(address) => zbus::connection::Builder::address(address).build().await,
            None => zbus::Connection::system().await,
        }
    }
}

async fn read(connection: &zbus::Connection) -> zbus::Result<u32> {
    let manager: zbus::Proxy<'_> = zbus::proxy::Builder::new(connection)
        .destination(SERVICE)
        .path(PATH)
        .interface(SERVICE)
        .cache_properties(CacheProperties::No)
        .build()
        .await?;
    manager.get_property("Metered").await
}

#[allow(clippy::needless_pass_by_value)]
fn unavailable(error: zbus::Error) -> MeteredError {
    MeteredError::Unavailable(error.to_string())
}

/// `NMMetered`: 0 unknown, 1 yes, 2 no, 3 guess-yes, 4 guess-no.
fn classify(value: u32) -> Result<ConnectionCost, MeteredError> {
    match value {
        1 | 3 => Ok(ConnectionCost::Metered),
        2 | 4 => Ok(ConnectionCost::Unmetered),
        _ => Err(MeteredError::Undefined),
    }
}

#[cfg(test)]
mod tests {
    use std::io::BufRead;
    use std::process::{Child, Command, Stdio};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};

    use super::*;

    #[test]
    fn states_are_classified_as_documented() {
        let expected = [
            Err(MeteredError::Undefined),
            Ok(ConnectionCost::Metered),
            Ok(ConnectionCost::Unmetered),
            Ok(ConnectionCost::Metered),
            Ok(ConnectionCost::Unmetered),
            Err(MeteredError::Undefined),
        ];
        for (value, expected) in (0..).zip(expected) {
            assert_eq!(classify(value), expected, "{value}");
        }
        assert_eq!(classify(u32::MAX), Err(MeteredError::Undefined));
    }

    /// Answers like NetworkManager, with the state a test sets.
    struct FakeManager(Arc<AtomicU32>);

    #[zbus::interface(name = "org.freedesktop.NetworkManager")]
    impl FakeManager {
        #[zbus(property)]
        fn metered(&self) -> u32 {
            self.0.load(Ordering::SeqCst)
        }
    }

    struct PrivateBus {
        daemon: Child,
        address: String,
    }

    impl Drop for PrivateBus {
        fn drop(&mut self) {
            let _ = self.daemon.kill();
            let _ = self.daemon.wait();
        }
    }

    /// `None` where `dbus-daemon` is not installed.
    fn private_bus() -> Option<PrivateBus> {
        let mut daemon = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut address = String::new();
        std::io::BufReader::new(daemon.stdout.take()?)
            .read_line(&mut address)
            .ok()?;
        Some(PrivateBus {
            daemon,
            address: address.trim().to_owned(),
        })
    }

    fn on(bus: &PrivateBus) -> Monitor {
        Monitor {
            address: Some(bus.address.clone()),
            ..Monitor::default()
        }
    }

    #[tokio::test]
    async fn every_state_is_read_from_a_real_bus() {
        let Some(bus) = private_bus() else {
            println!("SKIPPED: dbus-daemon is not installed");
            return;
        };
        let monitor = on(&bus);
        assert!(
            matches!(monitor.query().await, Err(MeteredError::Unavailable(_))),
            "no NetworkManager on this bus yet"
        );

        let state = Arc::new(AtomicU32::new(0));
        let service = zbus::connection::Builder::address(bus.address.as_str())
            .name(SERVICE)
            .serve_at(PATH, FakeManager(Arc::clone(&state)))
            .build()
            .await
            .expect("fake manager on the bus");
        for value in [1, 2, 3, 4, 0, 99, 1] {
            state.store(value, Ordering::SeqCst);
            assert_eq!(monitor.query().await, classify(value), "{value}");
        }
        let rounds = 200u32;
        let started = Instant::now();
        for _ in 0..rounds {
            assert_eq!(monitor.query().await, Ok(ConnectionCost::Metered));
        }
        let each = started.elapsed() / rounds;
        println!("S7.7: one property read takes {each:?} on a private bus");
        assert!(each < Duration::from_millis(50), "{each:?}");

        // The manager goes away, and a later one is found again.
        drop(service);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(matches!(
            monitor.query().await,
            Err(MeteredError::Unavailable(_))
        ));
    }

    #[tokio::test]
    async fn a_bus_that_never_answers_is_a_timeout() {
        let dir = tempfile::TempDir::new().expect("tempdir");
        let path = dir.path().join("bus");
        let _silent = std::os::unix::net::UnixListener::bind(&path).expect("socket");
        let monitor = super::super::ConnectionCostMonitor(Monitor {
            address: Some(format!("unix:path={}", path.display())),
            ..Monitor::default()
        });
        assert_eq!(monitor.query().await, Err(MeteredError::Timeout));
    }
}
