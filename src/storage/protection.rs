use anyhow::{Context, Result, ensure};
use std::path::Path;

pub(super) const MAGIC: &[u8] = b"YE-RUN\x01";

pub(super) fn transform(file: &Path, bytes: &[u8], encrypt: bool) -> Result<Vec<u8>> {
    let workspace = file
        .parent()
        .and_then(Path::parent)
        .context("missing workspace")?;
    let name = file
        .file_name()
        .and_then(|s| s.to_str())
        .context("missing run ID")?;
    let scope = workspace
        .file_name()
        .and_then(|s| s.to_str())
        .context("invalid workspace")?;
    let context = format!("ye-replay-v1/{scope}/{name}");
    ensure!(!bytes.is_empty(), "empty replay");
    platform(workspace, context.as_bytes(), bytes, encrypt)
}

pub(super) fn private(file: &Path, bytes: &[u8], encrypt: bool) -> Result<Vec<u8>> {
    let dir = file.parent().context("missing data directory")?;
    let scope = dir
        .file_name()
        .and_then(|s| s.to_str())
        .context("invalid data directory")?;
    let name = file
        .file_name()
        .and_then(|s| s.to_str())
        .context("invalid record name")?;
    ensure!(!bytes.is_empty(), "empty private record");
    platform(
        dir,
        format!("ye-data-v1/{scope}/{name}").as_bytes(),
        bytes,
        encrypt,
    )
}

#[cfg(windows)]
fn platform(_: &Path, context: &[u8], bytes: &[u8], encrypt: bool) -> Result<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    };
    fn blob(data: &[u8]) -> Result<CRYPT_INTEGER_BLOB> {
        Ok(CRYPT_INTEGER_BLOB {
            cbData: data.len().try_into()?,
            pbData: data.as_ptr().cast_mut(),
        })
    }
    let input = blob(bytes)?;
    let entropy = blob(context)?;
    let mut output = CRYPT_INTEGER_BLOB::default();
    let flags = CRYPTPROTECT_UI_FORBIDDEN;
    unsafe {
        let ok = if encrypt {
            CryptProtectData(&input, null(), &entropy, null(), null(), flags, &mut output)
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                &entropy,
                null(),
                null(),
                flags,
                &mut output,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error()).context("Windows data protection failed");
        }
        ensure!(!output.pbData.is_null(), "empty Windows replay data");
        let data = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        Ok(data)
    }
}

#[cfg(not(windows))]
fn platform(workspace: &Path, context: &[u8], bytes: &[u8], encrypt: bool) -> Result<Vec<u8>> {
    use ring::{
        aead::{Aad, CHACHA20_POLY1305, LessSafeKey, NONCE_LEN, Nonce, UnboundKey},
        rand::{SecureRandom, SystemRandom},
    };
    use std::{fs, io::Write, os::unix::fs::MetadataExt};
    let path = workspace.join(".replay-key-v1");
    let rng = SystemRandom::new();
    let random = |out: &mut [u8]| {
        rng.fill(out)
            .map_err(|_| anyhow::anyhow!("no secure randomness"))
    };
    if encrypt && !path.try_exists()? {
        let mut key = [0; 32];
        random(&mut key)?;
        let mut tmp = tempfile::NamedTempFile::new_in(workspace)?;
        tmp.write_all(&key)?;
        if let Err(e) = tmp.persist_noclobber(&path)
            && e.error.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(e.error.into());
        }
    }
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_file() && meta.mode() & 0o077 == 0 && meta.len() == 32,
        "insecure replay key"
    );
    let key = LessSafeKey::new(
        UnboundKey::new(&CHACHA20_POLY1305, &fs::read(path)?)
            .map_err(|_| anyhow::anyhow!("invalid replay key"))?,
    );
    let aad = Aad::from(context);
    if encrypt {
        let mut nonce = [0; NONCE_LEN];
        random(&mut nonce)?;
        let mut data = bytes.to_vec();
        key.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), aad, &mut data)
            .map_err(|_| anyhow::anyhow!("replay encryption failed"))?;
        Ok([nonce.as_slice(), &data].concat())
    } else {
        let (nonce, body) = bytes.split_at_checked(NONCE_LEN).context("short replay")?;
        let mut data = body.to_vec();
        let plain = key
            .open_in_place(
                Nonce::assume_unique_for_key(nonce.try_into()?),
                aad,
                &mut data,
            )
            .map_err(|_| anyhow::anyhow!("replay authentication failed"))?;
        Ok(plain.to_vec())
    }
}
