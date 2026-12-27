use std::io;
use std::path::Path;

use lattice_auth::atomic;
use lattice_base::pyjson::{dumps_indent2, OrderedMap};
use lattice_base::store::local_state;

pub(crate) fn read_for_update(path: &Path) -> io::Result<OrderedMap> {
    atomic::read_object_for_update(path)?;
    match local_state::read(path) {
        Ok(text) => Ok(serde_json::from_str(&text)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(OrderedMap::new()),
        Err(error) => Err(error),
    }
}

pub(crate) fn save(path: &Path, data: &OrderedMap) -> io::Result<()> {
    local_state::write(path, &dumps_indent2(data)?, atomic::try_write_text)
}
