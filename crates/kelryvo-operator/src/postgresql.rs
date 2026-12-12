//! Application-owned PostgreSQL bootstrap, staged before the database starts.
use crate::OperatorUnavailable;
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};
use zeroize::Zeroizing;

type Result<T> = std::result::Result<T, OperatorUnavailable>;
pub(crate) fn sql(password: &str) -> Zeroizing<String> {
    Zeroizing::new(format!(
        "CREATE ROLE kelryvo LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION PASSWORD '{password}';\nALTER DATABASE kelryvo OWNER TO kelryvo;\nALTER SCHEMA public OWNER TO kelryvo;\nREVOKE ALL ON DATABASE kelryvo FROM PUBLIC;\nREVOKE CREATE ON SCHEMA public FROM PUBLIC;\n"
    ))
}

fn valid_password(bytes: &[u8]) -> bool {
    bytes.len() == 64
        && bytes
            .iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
}

fn stage(directory: &Path, sql: &[u8]) -> Result<()> {
    let file = directory.join("10-app-role.sql");
    match OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o400)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&file)
    {
        Ok(mut f) => {
            f.write_all(sql).map_err(|_| OperatorUnavailable)?;
            f.sync_all().map_err(|_| OperatorUnavailable)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let mut f = OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW)
                .open(file)
                .map_err(|_| OperatorUnavailable)?;
            let st = f.metadata().map_err(|_| OperatorUnavailable)?;
            if !st.is_file()
                || st.nlink() != 1
                || st.mode() & 0o777 != 0o400
                || st.uid()
                    != fs::metadata("/proc/self")
                        .map_err(|_| OperatorUnavailable)?
                        .uid()
                || st.len() != sql.len() as u64
            {
                return Err(OperatorUnavailable);
            }
            let mut bytes = Zeroizing::new(Vec::new());
            f.read_to_end(&mut bytes).map_err(|_| OperatorUnavailable)?;
            if bytes.as_slice() != sql {
                return Err(OperatorUnavailable);
            }
            Ok(())
        }
        Err(_) => Err(OperatorUnavailable),
    }
}

/// Runs as the database UID against a dedicated writable emptyDir. No database
/// connection or SQL execution. The password-bearing SQL stays in a private
/// memory-backed volume mounted only by the database and this init container.
pub fn prepare(secrets: &Path, directory: &Path) -> Result<()> {
    if fs::metadata("/proc/self")
        .map_err(|_| OperatorUnavailable)?
        .uid()
        != 999
        || !secrets.is_absolute()
        || !directory.is_absolute()
    {
        return Err(OperatorUnavailable);
    }
    let st = fs::symlink_metadata(directory).map_err(|_| OperatorUnavailable)?;
    if !st.is_dir()
        || st.is_symlink()
        || st.mode() & 0o007 != 0
        || ![0, 999].contains(&st.uid())
        || st.gid() != 999
    {
        return Err(OperatorUnavailable);
    }
    let mut app = Zeroizing::new(Vec::new());
    for name in ["admin-password", "app-password"] {
        let bytes = Zeroizing::new(
            kelryvo_server::config::read_secret(secrets, name, 64)
                .map_err(|_| OperatorUnavailable)?,
        );
        if !valid_password(&bytes) {
            return Err(OperatorUnavailable);
        }
        if name == "app-password" {
            app = bytes;
        }
    }
    stage(
        directory,
        sql(std::str::from_utf8(&app).map_err(|_| OperatorUnavailable)?).as_bytes(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_passwords_that_could_change_bootstrap_sql() {
        assert!(valid_password(&[b'a'; 64]));
        for bytes in [
            b"' OR true--".as_slice(),
            &[b'A'; 64],
            &[b'a'; 63],
            &[b'a'; 65],
        ] {
            assert!(!valid_password(bytes));
        }
    }
    #[test]
    fn staging_is_idempotent_but_rejects_changed_or_linked_scripts() {
        let root = std::env::temp_dir().join(format!("kelryvo-pg-init-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        stage(&root, b"SELECT 1;\n").unwrap();
        stage(&root, b"SELECT 1;\n").unwrap();
        let file = root.join("10-app-role.sql");
        fs::remove_file(&file).unwrap();
        fs::write(&file, b"changed").unwrap();
        assert!(stage(&root, b"SELECT 1;\n").is_err());
        fs::remove_file(&file).unwrap();
        std::os::unix::fs::symlink("missing-script", &file).unwrap();
        assert!(stage(&root, b"SELECT 1;\n").is_err());
        fs::remove_dir_all(root).unwrap();
    }
}
