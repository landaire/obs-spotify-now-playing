use std::fs;
use std::fs::File;
use std::io;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::time::Duration;
use std::time::UNIX_EPOCH;

use serde::Deserialize;
use serde::Serialize;

use crate::credentials::AccessToken;
use crate::credentials::ClientId;
use crate::credentials::RefreshToken;
use crate::credentials::Session;
use crate::error::SessionFileError;
use crate::store::SessionStore;

/// The session, stored as JSON in a file only the user can read.
#[derive(Clone, Debug)]
pub struct SessionFile {
    path: PathBuf,
}

impl SessionFile {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The stored session, or `None` when the file does not exist.
    pub fn load(&self) -> Result<Option<Session>, SessionFileError> {
        let bytes = match fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(source) => return Err(SessionFileError::Read { path: self.path.clone(), source }),
        };

        let record: SessionRecord = serde_json::from_slice(&bytes).map_err(|error| SessionFileError::Decode {
            path: self.path.clone(),
            line: error.line(),
            column: error.column(),
        })?;

        record.into_session(&self.path).map(Some)
    }

    /// Replaces the file through a rename, so a crash never leaves a partial file.
    pub fn store(&self, session: &Session) -> Result<(), SessionFileError> {
        // A path with a file name always has a parent, possibly empty.
        let (Some(name), Some(directory)) = (self.path.file_name(), self.path.parent()) else {
            return Err(SessionFileError::NoFileName { path: self.path.clone() });
        };

        create_private_directory(directory)
            .map_err(|source| SessionFileError::CreateDirectory { path: directory.to_owned(), source })?;

        let bytes = serde_json::to_vec_pretty(&SessionRecord::from_session(session))
            .expect("structs of strings and integers always serialize");

        let mut temporary_name = name.to_owned();
        temporary_name.push(format!(".{}.tmp", std::process::id()));
        let temporary = self.path.with_file_name(temporary_name);

        let written = write_private_file(&temporary, &bytes).and_then(|()| fs::rename(&temporary, &self.path));
        if let Err(source) = written {
            // The temporary file may not exist; the write error is the one to report.
            let _ = fs::remove_file(&temporary);
            return Err(SessionFileError::Write { path: self.path.clone(), source });
        }

        Ok(())
    }

    /// Removes the file. A missing file is already the wanted state.
    pub fn delete(&self) -> Result<(), SessionFileError> {
        match fs::remove_file(&self.path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(SessionFileError::Delete { path: self.path.clone(), source }),
        }
    }
}

impl SessionStore for SessionFile {
    fn store(&mut self, session: &Session) -> Result<(), SessionFileError> {
        SessionFile::store(self, session)
    }
}

/// The JSON format of the session file.
#[derive(Serialize, Deserialize)]
pub(crate) struct SessionRecord {
    client_id: String,
    access_token: String,
    refresh_token: String,
    expires_at_epoch_seconds: u64,
}

impl SessionRecord {
    pub(crate) fn from_session(session: &Session) -> Self {
        // An expiry before the epoch is long past; 0 is equally expired.
        let expires_at_epoch_seconds =
            session.expires_at().duration_since(UNIX_EPOCH).map_or(0, |since_epoch| since_epoch.as_secs());

        Self {
            client_id: session.client_id().as_str().to_owned(),
            access_token: session.access_token().expose().to_owned(),
            refresh_token: session.refresh_token().expose().to_owned(),
            expires_at_epoch_seconds,
        }
    }

    fn into_session(self, path: &Path) -> Result<Session, SessionFileError> {
        let client_id = ClientId::parse(&self.client_id)
            .ok_or_else(|| SessionFileError::InvalidClientId { path: path.to_owned() })?;
        let expires_at = UNIX_EPOCH
            .checked_add(Duration::from_secs(self.expires_at_epoch_seconds))
            .ok_or_else(|| SessionFileError::ExpiryOutOfRange { path: path.to_owned() })?;

        Ok(Session::new(
            client_id,
            AccessToken::new(self.access_token),
            RefreshToken::new(self.refresh_token),
            expires_at,
        ))
    }
}

/// The session file in the OBS plugin configuration directory, shared by
/// the plugin and `spotify-sign-in`. `None` when the base directory
/// variable is unset.
pub fn default_session_path() -> Option<PathBuf> {
    let path = config_directory()?
        .join("obs-studio")
        .join("plugin_config")
        .join("obs-spotify-now-playing")
        .join("session.json");

    Some(path)
}

#[cfg(target_os = "macos")]
fn config_directory() -> Option<PathBuf> {
    Some(environment_path("HOME")?.join("Library").join("Application Support"))
}

#[cfg(windows)]
fn config_directory() -> Option<PathBuf> {
    environment_path("APPDATA")
}

#[cfg(all(unix, not(target_os = "macos")))]
fn config_directory() -> Option<PathBuf> {
    environment_path("XDG_CONFIG_HOME").or_else(|| Some(environment_path("HOME")?.join(".config")))
}

/// A path from an environment variable. Empty counts as unset.
fn environment_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from)
}

#[cfg(unix)]
fn create_private_directory(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;

    fs::DirBuilder::new().recursive(true).mode(0o700).create(path)
}

#[cfg(not(unix))]
fn create_private_directory(path: &Path) -> io::Result<()> {
    fs::create_dir_all(path)
}

#[cfg(unix)]
fn write_private_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;

    let mut file = File::options().write(true).create(true).truncate(true).mode(0o600).open(path)?;
    file.write_all(bytes)?;

    file.sync_all()
}

#[cfg(not(unix))]
fn write_private_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(bytes)?;

    file.sync_all()
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use super::*;

    /// A directory under the system temporary directory, removed on drop.
    struct TemporaryDirectory(PathBuf);

    impl TemporaryDirectory {
        fn new(name: &str) -> Self {
            let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
            let path = std::env::temp_dir().join(format!("spotify-api-{name}-{}-{nanos}", std::process::id()));

            Self(path)
        }
    }

    impl Drop for TemporaryDirectory {
        fn drop(&mut self) {
            // Cleanup failure leaves a file in the temporary directory only.
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn session() -> Session {
        Session::new(
            ClientId::parse("0123456789abcdef0123456789abcdef").unwrap(),
            AccessToken::new("fixture-access-token".to_owned()),
            RefreshToken::new("fixture-refresh-token".to_owned()),
            UNIX_EPOCH + Duration::from_secs(1_700_003_600),
        )
    }

    #[test]
    fn store_and_load_round_trip() {
        let directory = TemporaryDirectory::new("round-trip");
        let file = SessionFile::new(directory.0.join("nested").join("session.json"));

        file.store(&session()).unwrap();
        let loaded = file.load().unwrap().unwrap();

        insta::assert_json_snapshot!(SessionRecord::from_session(&loaded));
        assert_eq!(fs::read_dir(file.path().parent().unwrap()).unwrap().count(), 1, "temporary file left behind");
    }

    #[cfg(unix)]
    #[test]
    fn stored_file_is_private() {
        use std::os::unix::fs::PermissionsExt;

        let directory = TemporaryDirectory::new("private");
        let file = SessionFile::new(directory.0.join("session.json"));

        file.store(&session()).unwrap();
        file.store(&session()).unwrap();

        let file_mode = fs::metadata(file.path()).unwrap().permissions().mode() & 0o777;
        let directory_mode = fs::metadata(&directory.0).unwrap().permissions().mode() & 0o777;
        assert_eq!(file_mode, 0o600);
        assert_eq!(directory_mode, 0o700);
    }

    #[test]
    fn missing_file_loads_none() {
        let directory = TemporaryDirectory::new("missing");
        let file = SessionFile::new(directory.0.join("session.json"));

        assert!(file.load().unwrap().is_none());
    }

    #[test]
    fn delete_is_idempotent() {
        let directory = TemporaryDirectory::new("delete");
        let file = SessionFile::new(directory.0.join("session.json"));
        file.store(&session()).unwrap();

        file.delete().unwrap();
        file.delete().unwrap();

        assert!(file.load().unwrap().is_none());
    }

    #[test]
    fn malformed_file_reports_position_only() {
        let directory = TemporaryDirectory::new("malformed");
        let file = SessionFile::new(directory.0.join("session.json"));
        fs::create_dir_all(&directory.0).unwrap();
        fs::write(file.path(), br#"{"access_token": "secret-value", "refresh_token": 7}"#).unwrap();

        let error = file.load().unwrap_err();

        assert!(matches!(error, SessionFileError::Decode { .. }));
        assert!(!error.to_string().contains("secret-value"));
    }

    #[test]
    fn expiry_out_of_range_is_an_error() {
        let directory = TemporaryDirectory::new("expiry");
        let file = SessionFile::new(directory.0.join("session.json"));
        fs::create_dir_all(&directory.0).unwrap();
        let contents = format!(
            r#"{{"client_id": "abc", "access_token": "a", "refresh_token": "r", "expires_at_epoch_seconds": {}}}"#,
            u64::MAX
        );
        fs::write(file.path(), contents).unwrap();

        assert!(matches!(file.load(), Err(SessionFileError::ExpiryOutOfRange { .. })));
    }

    #[test]
    fn store_without_file_name_is_an_error() {
        let file = SessionFile::new(PathBuf::from("/"));

        assert!(matches!(file.store(&session()), Err(SessionFileError::NoFileName { .. })));
    }
}
