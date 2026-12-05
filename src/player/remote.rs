//! On-demand caching of remote audio so works can be played before download.
//!
//! asmr.one serves audio over plain HTTP, so the player fetches the file into
//! the cache directory once and then plays it from disk. A single worker
//! thread owns the transfer runtime: the interface thread blocks only while
//! the file it wants is still missing, and background prefetching can never
//! race with the foreground for the same path.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use crate::player::error::{PlayerError, Result};
use crate::service::download::{FileDownloader, Overwrite};
use crate::service::transport::Transport;

/// One remote file the player may need to materialise locally.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteTrack {
    pub url: String,
    pub cache_path: PathBuf,
}

struct Job {
    track: RemoteTrack,
    reply: Sender<Result<PathBuf>>,
}

/// Downloads remote tracks into a per-work cache directory.
///
/// The transfer runtime lives on its own thread because the player itself
/// runs synchronously inside the CLI's async runtime, where blocking on a
/// second runtime is not allowed.
pub struct RemoteCache {
    jobs: Sender<Job>,
}

impl RemoteCache {
    pub fn new(transport: Transport) -> Result<Arc<Self>> {
        let (jobs, queue) = channel::<Job>();
        let worker = std::thread::Builder::new()
            .name("asmrone-stream".into())
            .spawn(move || run_worker(transport, queue))
            .map_err(|err| PlayerError::Audio(format!("cannot start the cache worker: {err}")))?;
        // Detach: the worker exits once every sender is dropped.
        drop(worker);
        Ok(Arc::new(Self { jobs }))
    }

    /// Ensure the file is on disk and return its path.
    ///
    /// Blocks the calling thread while the transfer runs; the caller is
    /// expected to show a buffering indicator first.
    pub fn fetch(&self, track: &RemoteTrack) -> Result<PathBuf> {
        if track.cache_path.is_file() {
            return Ok(track.cache_path.clone());
        }
        self.request(track)?
            .recv()
            .map_err(|_| PlayerError::Audio("the cache worker dropped the request".into()))?
    }

    /// Queue a transfer and return the channel that will carry its result.
    ///
    /// The player uses this to keep the interface responsive while a track
    /// is being materialised.
    pub fn request(&self, track: &RemoteTrack) -> Result<Receiver<Result<PathBuf>>> {
        let (reply, answer) = channel();
        self.jobs
            .send(Job {
                track: track.clone(),
                reply,
            })
            .map_err(|_| PlayerError::Audio("the cache worker has stopped".into()))?;
        Ok(answer)
    }

    /// Warm the cache for a track in the background, without blocking the UI.
    ///
    /// Errors are ignored: the foreground fetch will report them properly if
    /// the file is still needed.
    pub fn prefetch(&self, track: RemoteTrack) {
        if track.cache_path.is_file() {
            return;
        }
        let (reply, _answer) = channel();
        let _ = self.jobs.send(Job { track, reply });
    }
}

fn run_worker(transport: Transport, queue: Receiver<Job>) {
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    while let Ok(job) = queue.recv() {
        let result = fetch_blocking(&runtime, &transport, &job.track);
        let _ = job.reply.send(result);
    }
}

fn fetch_blocking(
    runtime: &tokio::runtime::Runtime,
    transport: &Transport,
    track: &RemoteTrack,
) -> Result<PathBuf> {
    if track.cache_path.is_file() {
        return Ok(track.cache_path.clone());
    }
    if let Some(parent) = track.cache_path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| PlayerError::Io {
            path: parent.display().to_string(),
            source: err,
        })?;
    }
    let downloader = FileDownloader::new(transport.clone(), Overwrite::Replace);
    runtime
        .block_on(downloader.download(&track.url, &track.cache_path, None, None))
        .map_err(|err| PlayerError::Audio(format!("cannot fetch `{}`: {err}", track.url)))?;
    Ok(track.cache_path.clone())
}

/// Cache directory for one work's streamed files.
pub fn cache_dir(root: &Path, local_id: i64) -> PathBuf {
    root.join("stream").join(local_id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_dir_is_per_work() {
        assert_eq!(
            cache_dir(Path::new("/tmp/cache"), 123),
            PathBuf::from("/tmp/cache/stream/123")
        );
    }
}
