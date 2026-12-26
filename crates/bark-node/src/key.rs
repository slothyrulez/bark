use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use bark_link::LinkSecret;
use bark_proto::SigningKey;
use bark_store::{Store, StoreKey};
use zeroize::Zeroizing;

use crate::{Folders, open_private};

#[derive(Debug, thiserror::Error)]
pub enum KeyError {
    #[error(
        "there is a database but not its key: {} is missing",
        bark_client::shown::path(key)
    )]
    Lost { key: PathBuf },
    #[error(
        "other machines are paired with this one, but its key for them is missing: {}. Put it back. If \
         it is lost, take `listen` out of config.toml, end each pairing with `bark unpair`, and pair \
         again",
        bark_client::shown::path(key)
    )]
    LostLink { key: PathBuf },
    #[error("{} is not a key: it must have 32 bytes", bark_client::shown::path(.0))]
    Damaged(PathBuf),
    #[error("cannot use {}: {source}", bark_client::shown::path(path))]
    Io { path: PathBuf, source: io::Error },
}

/// The key of the database. `credentials` is what systemd puts in `CREDENTIALS_DIRECTORY`.
pub fn store_key(folders: &Folders, credentials: Option<&Path>) -> Result<StoreKey, KeyError> {
    let new = || Zeroizing::new(*StoreKey::generate().as_bytes());
    let key = secret(folders, credentials, "bark-key", "store.key", new)?;
    Ok(StoreKey::from_bytes(&key))
}

/// What this machine signs its messages with. Other machines know it by this key.
pub fn signing_key(folders: &Folders, credentials: Option<&Path>) -> Result<SigningKey, KeyError> {
    let new = || SigningKey::generate().to_bytes();
    let key = secret(folders, credentials, "bark-signing-key", "signing.key", new)?;
    Ok(SigningKey::from_bytes(&key))
}

/// What this machine proves on the link who it is. A new one is made unless `is_paired`, because the
/// other machines let in only the old one.
pub fn link_secret(
    folders: &Folders,
    credentials: Option<&Path>,
    is_paired: bool,
) -> Result<LinkSecret, KeyError> {
    let new = || LinkSecret::generate().to_bytes();
    let (credential, file) = ("bark-link-key", "link.key");
    let key = known(folders, credentials, credential, file)?;
    let key = match key {
        Some(key) => key,
        None if is_paired => {
            let key = folders.config.join(file);
            return Err(KeyError::LostLink { key });
        }
        None => made(folders, file, new)?,
    };
    Ok(LinkSecret::from_bytes(&key))
}

/// It makes a new one only when there is no database yet.
fn secret(
    folders: &Folders,
    credentials: Option<&Path>,
    credential: &str,
    file: &str,
    new: impl FnOnce() -> Zeroizing<[u8; 32]>,
) -> Result<Zeroizing<[u8; 32]>, KeyError> {
    if let Some(key) = known(folders, credentials, credential, file)? {
        return Ok(key);
    }
    let database = folders.database();
    let failed = |source| KeyError::Io {
        path: database.clone(),
        source,
    };
    if Store::exists(&database).map_err(failed)? {
        let key = folders.config.join(file);
        return Err(KeyError::Lost { key });
    }
    made(folders, file, new)
}

/// The one systemd opened for this service (`LoadCredentialEncrypted=`), otherwise the one in a
/// private file beside the configuration.
fn known(
    folders: &Folders,
    credentials: Option<&Path>,
    credential: &str,
    file: &str,
) -> Result<Option<Zeroizing<[u8; 32]>>, KeyError> {
    if let Some(path) = credentials.map(|folder| folder.join(credential))
        && exists(&path)?
    {
        return read(&path, File::open(&path)).map(Some);
    }
    let path = folders.config.join(file);
    if exists(&path)? {
        return read(&path, open_private(&path)).map(Some);
    }
    Ok(None)
}

fn made(
    folders: &Folders,
    file: &str,
    new: impl FnOnce() -> Zeroizing<[u8; 32]>,
) -> Result<Zeroizing<[u8; 32]>, KeyError> {
    let (path, key) = (folders.config.join(file), new());
    save(&path, &key).map_err(|source| KeyError::Io { path, source })?;
    Ok(key)
}

/// A link counts, also when it leads nowhere.
fn exists(path: &Path) -> Result<bool, KeyError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(KeyError::Io {
            path: path.into(),
            source,
        }),
    }
}

fn read(path: &Path, file: io::Result<File>) -> Result<Zeroizing<[u8; 32]>, KeyError> {
    // One byte more than a key, to notice a file that is too long.
    let mut bytes = Zeroizing::new([0; 33]);
    let mut length = 0;
    let filled = file.and_then(|mut file| {
        while length < bytes.len() {
            match file.read(&mut bytes[length..])? {
                0 => break,
                more => length += more,
            }
        }
        Ok(())
    });
    filled.map_err(|source| KeyError::Io {
        path: path.into(),
        source,
    })?;
    match bytes[..length].first_chunk() {
        Some(key) if length == key.len() => Ok(Zeroizing::new(*key)),
        _ => Err(KeyError::Damaged(path.into())),
    }
}

/// Written whole under another name first, so a key file is never half a key. On disk before
/// anything is encrypted with it.
fn save(path: &Path, key: &[u8; 32]) -> io::Result<()> {
    let new = path.with_extension("key.new");
    let mut file = open_private(&new)?;
    file.set_len(0)?;
    file.write_all(key)?;
    file.sync_all()?;
    fs::rename(&new, path)?;
    File::open(path.parent().unwrap_or(Path::new("/")))?.sync_all()
}
