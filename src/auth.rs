use anyhow::{Context, Result, ensure};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::Path,
};
use subtle::ConstantTimeEq;

#[derive(Clone)]
pub struct Token(String);

impl Token {
    pub fn accepts(&self, candidate: &str) -> bool {
        bool::from(self.0.as_bytes().ct_eq(candidate.as_bytes()))
    }

    pub fn bearer(&self) -> String {
        format!("Bearer {}", self.0)
    }
}

pub fn read_token(path: &Path) -> Result<Token> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path).with_context(|| {
        format!(
            "cannot read token file {}; start the service first",
            path.display()
        )
    })?;
    validate_file(&file)?;
    let mut text = String::new();
    file.take(130).read_to_string(&mut text)?;
    let value = text.trim();
    ensure!(
        value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()),
        "token file must contain exactly 64 hexadecimal characters"
    );
    Ok(Token(value.into()))
}

fn validate_file(file: &File) -> Result<()> {
    let metadata = file.metadata()?;
    ensure!(metadata.is_file(), "token path must be a regular file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(
            metadata.permissions().mode() & 0o077 == 0,
            "token file permissions must exclude group and other users (chmod 600)"
        );
    }
    Ok(())
}

pub fn load_or_create_token(path: &Path) -> Result<Token> {
    if let Some(parent) = path.parent().filter(|path| !path.as_os_str().is_empty()) {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(parent)?;
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(path) {
        Ok(mut file) => {
            let mut random = [0u8; 32];
            getrandom::fill(&mut random)
                .map_err(|error| anyhow::anyhow!("cannot generate token: {error}"))?;
            let value: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
            writeln!(file, "{value}")?;
            file.sync_all()?;
            Ok(Token(value))
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => read_token(path),
        Err(error) => Err(error).context("cannot create token file"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn token_is_persistent_and_does_not_accept_partial_matches() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("data/token");
        let first = load_or_create_token(&path).unwrap();
        let second = load_or_create_token(&path).unwrap();
        assert_eq!(first.bearer(), second.bearer());
        assert!(!first.accepts(""));
        assert!(!first.accepts(&first.0[..63]));
        assert!(first.accepts(&second.0));
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlinks_and_world_readable_tokens() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("token");
        load_or_create_token(&target).unwrap();
        let link = temp.path().join("link");
        symlink(&target, &link).unwrap();
        assert!(read_token(&link).is_err());
        fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_token(&target).is_err());
    }
}
