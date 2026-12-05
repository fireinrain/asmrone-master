use std::path::{Path, PathBuf};

use futures_util::StreamExt;
use tokio::io::AsyncWriteExt;

use crate::service::error::{Result, ServiceError};
use crate::service::transport::Transport;

/// Policy for files that already exist on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overwrite {
    /// Skip existing files, leaving them untouched.
    Skip,
    /// Replace existing files with freshly downloaded content.
    Replace,
}

/// How a single file's transfer ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Downloaded,
    Skipped,
    /// The server refused the range request; the caller should retry from 0.
    RangeRejected,
}

/// A per-file progress callback invoked with the target path, bytes written,
/// and the total size when the server reported one.
pub type ProgressFn = std::sync::Arc<dyn Fn(&Path, u64, Option<u64>) + Send + Sync>;

/// Downloads individual files over HTTP, resuming partial transfers.
///
/// Files are written to `<name>.part` first and renamed on completion, so a
/// crash never leaves a truncated file that looks finished. On restart the
/// `.part` size becomes the range offset.
pub struct FileDownloader {
    transport: Transport,
    overwrite: Overwrite,
}

impl FileDownloader {
    pub fn new(transport: Transport, overwrite: Overwrite) -> Self {
        Self {
            transport,
            overwrite,
        }
    }

    /// Download `url` into `destination`, resuming a `.part` file if present.
    ///
    /// When the server rejects a range request the partial file is discarded
    /// and the transfer restarts once from byte zero.
    pub async fn download(
        &self,
        url: &str,
        destination: &Path,
        token: Option<&str>,
        progress: Option<ProgressFn>,
    ) -> Result<Outcome> {
        match self
            .transfer(url, destination, token, progress.clone())
            .await?
        {
            Outcome::RangeRejected => self.transfer(url, destination, token, progress).await,
            outcome => Ok(outcome),
        }
    }

    async fn transfer(
        &self,
        url: &str,
        destination: &Path,
        token: Option<&str>,
        progress: Option<ProgressFn>,
    ) -> Result<Outcome> {
        if destination.exists() {
            if self.overwrite == Overwrite::Skip {
                return Ok(Outcome::Skipped);
            }
            std::fs::remove_file(destination).map_err(|err| ServiceError::Io {
                path: destination.display().to_string(),
                source: err,
            })?;
        }
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent).map_err(|err| ServiceError::Io {
                path: parent.display().to_string(),
                source: err,
            })?;
        }
        let partial = partial_path(destination);
        let resume_from = std::fs::metadata(&partial)
            .ok()
            .map(|meta| meta.len())
            .filter(|len| *len > 0);

        let response = self
            .transport
            .stream_absolute(url, token, resume_from)
            .await?;
        let status = response.status();
        if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
            let _ = std::fs::remove_file(&partial);
            return Ok(Outcome::RangeRejected);
        }

        let append = resume_from.is_some() && status == reqwest::StatusCode::PARTIAL_CONTENT;
        let offset = if append { resume_from.unwrap_or(0) } else { 0 };
        let total = response.content_length().map(|length| length + offset);

        let mut file = if append {
            tokio::fs::OpenOptions::new()
                .append(true)
                .open(&partial)
                .await
        } else {
            tokio::fs::File::create(&partial).await
        }
        .map_err(|err| ServiceError::Io {
            path: partial.display().to_string(),
            source: err,
        })?;

        let mut written = offset;
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk
                .map_err(|err| ServiceError::Network(format!("transfer interrupted: {err}")))?;
            file.write_all(&chunk)
                .await
                .map_err(|err| ServiceError::Io {
                    path: partial.display().to_string(),
                    source: err,
                })?;
            written += chunk.len() as u64;
            if let Some(progress) = &progress {
                progress(destination, written, total);
            }
        }
        file.flush().await.map_err(|err| ServiceError::Io {
            path: partial.display().to_string(),
            source: err,
        })?;
        drop(file);

        if let Some(expected) = total
            && written != expected
        {
            return Err(ServiceError::Download(format!(
                "incomplete transfer for `{}`: got {written} of {expected} bytes",
                destination.display()
            )));
        }

        std::fs::rename(&partial, destination).map_err(|err| ServiceError::Io {
            path: destination.display().to_string(),
            source: err,
        })?;
        Ok(Outcome::Downloaded)
    }
}

/// The `.part` sibling used during an in-flight transfer.
pub fn partial_path(destination: &Path) -> PathBuf {
    let mut name = destination
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    name.push_str(".part");
    destination.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_path_appends_suffix() {
        assert_eq!(
            partial_path(Path::new("/tmp/work/track.mp3")),
            PathBuf::from("/tmp/work/track.mp3.part")
        );
    }

    #[test]
    fn skips_existing_file() {
        let dir = std::env::temp_dir().join(format!("asmrone-dl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let target = dir.join("exists.mp3");
        std::fs::write(&target, b"data").expect("write");
        let transport = Transport::new("https://example.com", None, 1, 0.0).expect("transport");
        let downloader = FileDownloader::new(transport, Overwrite::Skip);
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let outcome = runtime
            .block_on(downloader.download("https://example.com/x", &target, None, None))
            .expect("skip");
        assert_eq!(outcome, Outcome::Skipped);
        std::fs::remove_dir_all(&dir).ok();
    }
}
