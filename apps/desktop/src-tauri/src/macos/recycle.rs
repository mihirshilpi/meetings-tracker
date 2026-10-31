//! `NSWorkspace.recycleURLs` (moves to ~/.Trash). `storage_root` is unused on macOS (kept for signature parity).
use camino::Utf8Path;

pub fn recycle(path: &Utf8Path, storage_root: &Utf8Path) -> crate::Result<()> {
    todo!()
}
