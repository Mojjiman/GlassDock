//! Zip files, read and written by the `tar` that comes with Windows, so that none of it has to be built here.

use std::fs::File;
use std::io::{Error, ErrorKind, Result};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

/// Everything runs in a folder with plain names: the tool trips over letters that the system's old code page lacks.
fn tar(folder: &Path, arguments: &[&str], into: &Path) -> Result<()> {
    let system = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let program = PathBuf::from(system).join(r"System32\tar.exe");
    let done = Command::new(program)
        .args(arguments)
        .current_dir(folder)
        .creation_flags(CREATE_NO_WINDOW.0)
        .stdin(Stdio::null())
        .stdout(File::create(into)?)
        .stderr(Stdio::piped())
        .output()?;
    if done.status.success() {
        return Ok(());
    }
    let why = String::from_utf8_lossy(&done.stderr);
    Err(Error::new(ErrorKind::InvalidData, why.trim().to_string()))
}

/// Writes one file of a zip to `into`.
pub fn unpack(zip: &Path, name: &str, into: &Path) -> Result<()> {
    let (Some(folder), Some(file)) = (zip.parent(), zip.file_name()) else {
        return Err(ErrorKind::InvalidInput.into());
    };
    tar(folder, &["-xOf", &file.to_string_lossy(), name], into)
}

/// Makes a zip of these files, named from `folder` on.
pub fn pack(folder: &Path, files: &[String], into: &Path) -> Result<()> {
    let mut arguments = vec!["--format", "zip", "-cf", "-"];
    arguments.extend(files.iter().map(String::as_str));
    tar(folder, &arguments, into)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_goes_in_comes_out() {
        let folder = std::env::temp_dir().join(format!("글래스독-zip-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("logs")).unwrap();
        // Line ends and every byte survive.
        let bytes: Vec<u8> = (0..100_000u32).map(|i| (i % 257) as u8).collect();
        std::fs::write(folder.join("settings.json"), "{}\n").unwrap();
        std::fs::write(folder.join("logs/a.log"), &bytes).unwrap();
        let (zip, out) = (folder.join("all.zip"), folder.join("out.bin"));
        let files = ["settings.json".to_string(), "logs/a.log".to_string()];
        pack(&folder, &files, &zip).unwrap();
        let packed = std::fs::metadata(&zip).unwrap().len();
        unpack(&zip, "logs/a.log", &out).unwrap();
        let read = std::fs::read(&out).unwrap();
        let missing = unpack(&zip, "GlassDock.exe", &out);
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(read == bytes);
        assert!(packed < bytes.len() as u64 / 2, "{packed} bytes packed");
        assert!(missing.is_err());
    }
}
