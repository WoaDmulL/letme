//! The restore token lets the portal start the next session without its dialog. Anyone who
//! reads it can start a session as `letme`, so it lives in a file only the user can read.

use std::fs::{self, DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;

/// The portal's tokens are a few dozen letters, digits, `-` and `_`.
const MAX_TOKEN: usize = 256;

/// The token the file holds; `None` when there is none, or it is not one.
pub(crate) fn read(file: &Path) -> Option<String> {
    let text = fs::read_to_string(file).ok()?;
    let token = text.trim();
    is_token(token).then(|| token.to_owned())
}

pub(crate) fn is_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= MAX_TOKEN
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// Keeps `token` for the next run, or removes the old one when the portal gave none. The new
/// file replaces the old at once, so a reader never sees half a token. Each process writes a file
/// of its own first: a keeper and a new command can save at once.
pub(crate) fn save(file: &Path, token: Option<&str>) -> io::Result<()> {
    let Some(token) = token.filter(|token| is_token(token)) else {
        return match fs::remove_file(file) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            Ok(()) | Err(_) => Ok(()),
        };
    };
    if let Some(dir) = file.parent() {
        DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    let partial = file.with_extension(format!("partial-{}", std::process::id()));
    let mut writer = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&partial)?;
    writer.write_all(token.as_bytes())?;
    writer.sync_all()?;
    fs::rename(&partial, file)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("letme-token-{}-{name}", std::process::id()));
        let _fresh = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_saved_token_reads_back_and_only_the_user_can_read_it() {
        let dir = scratch("saved");
        let file = dir.join("state").join("restore-token");
        save(&file, Some("a1B2-c3_d4")).unwrap();
        assert_eq!(read(&file).as_deref(), Some("a1B2-c3_d4"));
        let mode = fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let dir_mode = fs::metadata(file.parent().unwrap())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(dir_mode & 0o777, 0o700);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn no_new_token_removes_the_old_one() {
        let dir = scratch("removed");
        let file = dir.join("restore-token");
        save(&file, Some("old")).unwrap();
        save(&file, None).unwrap();
        assert_eq!(read(&file), None);
        save(&file, None).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_that_holds_no_token_gives_none() {
        let dir = scratch("invalid");
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("restore-token");
        fs::write(&file, "not a token\n").unwrap();
        assert_eq!(read(&file), None);
        assert_eq!(read(&dir.join("missing")), None);
        fs::remove_dir_all(dir).unwrap();
    }
}
