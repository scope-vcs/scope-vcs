use crate::error::VcsError;
use std::{panic::resume_unwind, thread};

const BYTES_PER_LINE: usize = 256;
const ROOM_EVERY_CALLER_HAS: usize = 1024 * 1024;

pub(crate) fn with_room_for_lines<T: Send>(
    files: &[&[u8]],
    compare: impl FnOnce() -> T + Send,
) -> Result<T, VcsError> {
    let lines = files
        .iter()
        .map(|file| 1 + file.iter().filter(|byte| **byte == b'\n').count())
        .sum::<usize>();
    let room = lines.saturating_mul(BYTES_PER_LINE);
    if room <= ROOM_EVERY_CALLER_HAS {
        return Ok(compare());
    }
    thread::scope(|scope| {
        thread::Builder::new()
            .name("compare-lines".into())
            .stack_size(room.saturating_add(ROOM_EVERY_CALLER_HAS))
            .spawn_scoped(scope, compare)
            .map_err(|_| VcsError::TooManyLines)?
            .join()
            .map_or_else(|panic| resume_unwind(panic), Ok)
    })
}
