//! Optional, one-time H.264 conversion when the Windows video decoder rejects a file.

use std::io::{self, Read};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::Duration;

use sha2::{Digest, Sha256};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;

fn ffmpeg_path() -> io::Result<PathBuf> {
    // Never search the wallpaper's directory or a relative working directory.
    let exe = std::env::current_exe()?;
    let bundled = exe.with_file_name("ffmpeg.exe");
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::iter::once(bundled)
        .chain(std::env::split_paths(&path).filter(|p| p.is_absolute()).map(|p| p.join("ffmpeg.exe")))
        .find(|p| p.is_file())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound,
            "install a Windows decoder for this video or put ffmpeg.exe next to Vesper or on PATH"))
}

fn cache_name(source: &Path, cancelled: &AtomicBool) -> io::Result<String> {
    let mut file = std::fs::File::open(source)?;
    let mut key = Sha256::new();
    let mut buf = vec![0; 128 * 1024];
    while !cancelled.load(Ordering::Relaxed) {
        let count = file.read(&mut buf)?;
        if count == 0 {
            return Ok(format!("{:x}.mp4", key.finalize()));
        }
        key.update(&buf[..count]);
    }
    Err(io::ErrorKind::Interrupted.into())
}

/// One job per shared video stream. Hashing and encoding both run off the render thread.
pub(crate) struct Conversion {
    result: mpsc::Receiver<io::Result<PathBuf>>,
    cancelled: Arc<AtomicBool>,
}

impl Conversion {
    pub fn start(source: &Path) -> io::Result<Self> {
        let source = source.to_owned();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        let (tx, result) = mpsc::channel();
        std::thread::Builder::new()
            .name("video-compat".into())
            .spawn(move || {
                let _ = tx.send(compatible_copy(&source, &stop));
            })?;
        Ok(Self { result, cancelled })
    }

    pub fn poll(&self) -> io::Result<Option<PathBuf>> {
        match self.result.try_recv() {
            Ok(result) => result.map(Some),
            Err(mpsc::TryRecvError::Empty) => Ok(None),
            Err(mpsc::TryRecvError::Disconnected) => {
                Err(io::Error::other("video conversion worker exited"))
            }
        }
    }
}

impl Drop for Conversion {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

fn compatible_copy(source: &Path, cancelled: &AtomicBool) -> io::Result<PathBuf> {
    let cache = dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("vesper-engine/cache/video");
    let destination = cache.join(cache_name(source, cancelled)?);
    if destination.is_file() {
        return Ok(destination);
    }

    let ffmpeg = ffmpeg_path()?;
    std::fs::create_dir_all(&cache)?;
    let temp = tempfile::Builder::new()
        .suffix(".part")
        .tempfile_in(cache)?
        .into_temp_path();
    let mut child = Command::new(ffmpeg)
        .creation_flags(CREATE_NO_WINDOW.0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .args(["-nostdin", "-y", "-protocol_whitelist", "file"])
        .args([
            "-format_whitelist",
            "mov,matroska,webm,avi",
            "-threads",
            "2",
            "-i",
        ])
        .arg(source)
        .args([
            "-map",
            "0:v:0",
            "-map",
            "0:a:0?",
            "-vf",
            "pad=ceil(iw/2)*2:ceil(ih/2)*2",
        ])
        .args([
            "-c:v", "libx264", "-threads", "4", "-preset", "veryfast", "-crf", "18",
        ])
        .args(["-pix_fmt", "yuv420p", "-c:a", "aac", "-f", "mp4"])
        .arg(&temp)
        .spawn()?;
    let status = loop {
        if cancelled.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::ErrorKind::Interrupted.into());
        }
        if let Some(status) = child.try_wait()? {
            break status;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    if !status.success() || temp.metadata()?.len() == 0 {
        return Err(io::Error::other(format!(
            "FFmpeg conversion failed ({status})"
        )));
    }
    // Two paths may have identical contents. Only publish a completed conversion.
    match temp.persist_noclobber(&destination) {
        Ok(()) => Ok(destination),
        Err(_) if destination.is_file() => Ok(destination),
        Err(err) => Err(err.error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_downloads_reuse_a_copy_but_changed_content_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("a.mp4");
        let second = dir.path().join("b.mp4");
        let cancelled = AtomicBool::new(false);
        std::fs::write(&first, b"abc").unwrap();
        std::fs::copy(&first, &second).unwrap();
        let key = cache_name(&first, &cancelled).unwrap();
        assert_eq!(key, cache_name(&second, &cancelled).unwrap());
        std::fs::write(&second, b"xyz").unwrap();
        assert_ne!(key, cache_name(&second, &cancelled).unwrap());
    }
}
