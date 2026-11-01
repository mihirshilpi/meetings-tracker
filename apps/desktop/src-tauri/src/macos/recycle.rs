//! Move a meeting folder to the user's Trash (`~/.Trash`, so Finder's "Put Back" and "Empty Trash" apply).
//! `storage_root` is unused on macOS (kept for signature parity with the Linux stub, which trashes into it).
//!
//! BACKEND-SPEC 1.6 names `NSWorkspace.recycleURLs`, which is asynchronous and reports through a completion block.
//! This uses `-[NSFileManager trashItemAtURL:resultingItemURL:error:]` instead: the same Trash move, but synchronous
//! with an `NSError`, which is what the synchronous `Result` signature needs (and it needs no block; see `block.rs`).

use camino::Utf8Path;
use objc2::rc::autoreleasepool;
use objc2_foundation::{NSFileManager, NSString, NSURL};

/// `NSFileNoSuchFileError` in `NSCocoaErrorDomain`.
const NS_FILE_NO_SUCH_FILE: isize = 4;
/// `NSFileWriteNoPermissionError` in `NSCocoaErrorDomain`.
const NS_FILE_WRITE_NO_PERMISSION: isize = 513;

fn io(path: &Utf8Path, e: std::io::Error) -> crate::Error {
    crate::Error::Core(mt_core::Error::Io {
        path: path.to_owned(),
        source: e,
    })
}

/// Moves `path` (file or folder) to the Trash. A missing `path` is `Error::Core(Io(NotFound))`, like the Linux stub.
pub fn recycle(path: &Utf8Path, _storage_root: &Utf8Path) -> crate::Result<()> {
    if std::fs::symlink_metadata(path).is_err() {
        return Err(io(
            path,
            std::io::Error::new(std::io::ErrorKind::NotFound, "nothing to recycle"),
        ));
    }
    autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(path.as_str()));
        let manager = NSFileManager::defaultManager();
        let mut resulting: Option<objc2::rc::Retained<NSURL>> = None;
        match manager.trashItemAtURL_resultingItemURL_error(&url, Some(&mut resulting)) {
            Ok(()) => {
                let to = resulting
                    .and_then(|u| u.path())
                    .map(|p| p.to_string())
                    .unwrap_or_default();
                tracing::info!(from = %path, to = %to, "recycled to Trash");
                Ok(())
            }
            Err(err) => {
                let code = err.code();
                let kind = match code {
                    NS_FILE_NO_SUCH_FILE => std::io::ErrorKind::NotFound,
                    NS_FILE_WRITE_NO_PERMISSION => std::io::ErrorKind::PermissionDenied,
                    _ => std::io::ErrorKind::Other,
                };
                let message = format!("{} ({} {code})", err.localizedDescription(), err.domain());
                tracing::warn!(%path, error = %message, "recycle to Trash failed");
                Err(io(path, std::io::Error::new(kind, message)))
            }
        }
    })
}
