//! Mutter DisplayConfig power-state access. Real-machine use in this round is read-only.

use thiserror::Error;
use zbus::proxy::{Builder, CacheProperties, Proxy};

const SERVICE: &str = "org.gnome.Mutter.DisplayConfig";
const PATH: &str = "/org/gnome/Mutter/DisplayConfig";
const INTERFACE: &str = "org.gnome.Mutter.DisplayConfig";
const PROPERTY: &str = "PowerSaveMode";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerSaveMode {
    On,
    Standby,
    Suspend,
    Off,
    Unknown(i32),
}

impl PowerSaveMode {
    pub fn raw(self) -> i32 {
        match self {
            Self::On => 0,
            Self::Standby => 1,
            Self::Suspend => 2,
            Self::Off => 3,
            Self::Unknown(value) => value,
        }
    }
}

impl From<i32> for PowerSaveMode {
    fn from(value: i32) -> Self {
        match value {
            0 => Self::On,
            1 => Self::Standby,
            2 => Self::Suspend,
            3 => Self::Off,
            other => Self::Unknown(other),
        }
    }
}

#[derive(Debug, Error)]
pub enum PowerError {
    #[error("Mutter display power unavailable: {0}")]
    Unavailable(String),
}

pub struct MutterPower {
    conn: zbus::Connection,
}

impl MutterPower {
    pub async fn session() -> Result<Self, PowerError> {
        let conn = zbus::Connection::session()
            .await
            .map_err(|e| PowerError::Unavailable(e.to_string()))?;
        Ok(Self::with_connection(conn))
    }

    pub fn with_connection(conn: zbus::Connection) -> Self {
        Self { conn }
    }

    async fn proxy(&self) -> Result<Proxy<'_>, PowerError> {
        Builder::<Proxy<'_>>::new(&self.conn)
            .destination(SERVICE)
            .and_then(|b| b.path(PATH))
            .and_then(|b| b.interface(INTERFACE))
            .map_err(|e| PowerError::Unavailable(e.to_string()))?
            .cache_properties(CacheProperties::No)
            .build()
            .await
            .map_err(|e| PowerError::Unavailable(e.to_string()))
    }

    pub async fn power_save_mode(&self) -> Result<PowerSaveMode, PowerError> {
        let value: i32 = self
            .proxy()
            .await?
            .get_property(PROPERTY)
            .await
            .map_err(|e| PowerError::Unavailable(e.to_string()))?;
        Ok(PowerSaveMode::from(value))
    }

    pub async fn display_sleep(&self) -> Result<(), PowerError> {
        self.set_power_save_mode(3).await
    }

    pub async fn display_wake(&self) -> Result<(), PowerError> {
        self.set_power_save_mode(0).await
    }

    async fn set_power_save_mode(&self, value: i32) -> Result<(), PowerError> {
        self.proxy()
            .await?
            .set_property(PROPERTY, value)
            .await
            .map_err(|e| PowerError::Unavailable(e.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use zbus::{connection, interface};

    struct MockDisplayConfig {
        writes: Arc<Mutex<Vec<i32>>>,
    }

    #[interface(interface = "org.gnome.Mutter.DisplayConfig")]
    impl MockDisplayConfig {
        #[zbus(property)]
        fn power_save_mode(&self) -> i32 {
            *self
                .writes
                .lock()
                .expect("mock mutex poisoned")
                .last()
                .unwrap_or(&0)
        }

        #[zbus(property)]
        fn set_power_save_mode(&mut self, value: i32) {
            self.writes.lock().expect("mock mutex poisoned").push(value);
        }
    }

    #[tokio::test]
    async fn mutter_power_read_write_over_p2p() {
        let writes = Arc::new(Mutex::new(vec![0]));
        let (client_socket, server_socket) = tokio::net::UnixStream::pair().unwrap();
        let guid = zbus::Guid::generate();
        let server_builder = connection::Builder::unix_stream(server_socket)
            .server(guid)
            .unwrap()
            .p2p()
            .serve_at(
                PATH,
                MockDisplayConfig {
                    writes: Arc::clone(&writes),
                },
            )
            .unwrap();
        let client_builder = connection::Builder::unix_stream(client_socket).p2p();
        let (_server_conn, client_conn) = tokio::try_join!(
            server_builder.build(),
            client_builder
                .method_timeout(std::time::Duration::from_secs(2))
                .build()
        )
        .unwrap();

        let power = MutterPower::with_connection(client_conn);
        assert_eq!(power.power_save_mode().await.unwrap(), PowerSaveMode::On);
        power.display_sleep().await.unwrap();
        assert_eq!(power.power_save_mode().await.unwrap(), PowerSaveMode::Off);
        power.display_wake().await.unwrap();
        assert_eq!(power.power_save_mode().await.unwrap(), PowerSaveMode::On);
        assert_eq!(
            writes.lock().expect("mock mutex poisoned").as_slice(),
            &[0, 3, 0]
        );
    }
}
