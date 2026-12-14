//! One module per subcommand.

pub mod anims;
pub mod bundle_delete;
pub mod bundle_write;
pub mod diff;
pub mod extract;
pub mod formats;
pub mod get;
pub mod info;
pub mod ls;
pub mod map;
pub mod materials;
pub mod meshes;
pub mod objects;
pub mod package;
pub mod paths;
pub mod peek;
pub mod retarget;
pub mod retarget_check;
pub mod scene;
pub mod set;
pub mod strip;
pub mod textures;
pub mod tree;
pub mod usage;
pub mod yaml;
pub mod yaml_parse;

use unity_asset_io::{Bundle, ObjectEntry, SerializedFile};

/// Every object of every SerializedFile of the bundle, in file order.
pub fn all_objects(bundle: &Bundle) -> impl Iterator<Item = (&SerializedFile, &ObjectEntry)> {
    bundle
        .files()
        .iter()
        .flat_map(|f| f.objects().iter().map(move |o| (f, o)))
}

/// Map `f` over `items` on all cores, keeping the input order.
///
/// The work runs on the caller's thread with [`std::thread::scope`] — the workers borrow
/// `items` and `f`, so it cannot move to `spawn_blocking` — and [`tokio::task::block_in_place`]
/// tells the runtime that this thread is busy, so the other tasks keep running.
pub async fn par_map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    tokio::task::block_in_place(|| {
        let threads = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(items.len().max(1));
        let chunk = items.len().div_ceil(threads).max(1);
        std::thread::scope(|s| {
            let handles: Vec<_> = items
                .chunks(chunk)
                .map(|part| s.spawn(|| part.iter().map(&f).collect::<Vec<R>>()))
                .collect();
            // A worker that panicked must not silently shrink the output (the manifest
            // counts would be wrong), so surface the panic instead of dropping its chunk.
            let mut out = Vec::with_capacity(items.len());
            for handle in handles {
                match handle.join() {
                    Ok(chunk) => out.extend(chunk),
                    Err(payload) => std::panic::resume_unwind(payload),
                }
            }
            out
        })
    })
}
