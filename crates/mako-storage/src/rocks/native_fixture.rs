//! Reopen an offline image for native fault injection only. Row families
//! order equal user keys by descending HLC. Engine metadata is bytewise.
use rocksdb::{DB, Options};
use std::path::Path;

fn split(key: &[u8]) -> (&[u8], &[u8]) {
    key.split_at(key.len().saturating_sub(16))
}

fn row_options() -> Options {
    let mut options = Options::default();
    options.set_comparator_with_ts(
        "mako.Hlc128BE.v1",
        16,
        Box::new(|a, b| {
            let (a, first) = split(a);
            let (b, second) = split(b);
            a.cmp(b).then(second.cmp(first))
        }),
        Box::new(<[u8]>::cmp),
        Box::new(|a, first, b, second| {
            let a = if first { split(a).0 } else { a };
            let b = if second { split(b).0 } else { b };
            a.cmp(b)
        }),
    );
    options
}

pub fn open(path: &Path) -> Result<DB, rocksdb::Error> {
    let options = Options::default();
    let families = DB::list_cf(&options, path)?.into_iter().map(|name| {
        let family = if name == "__mako_internal_v2" {
            Options::default()
        } else {
            row_options()
        };
        (name, family)
    });
    DB::open_cf_with_opts(&options, path, families)
}
