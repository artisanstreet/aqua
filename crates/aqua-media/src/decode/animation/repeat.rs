use std::io::{ErrorKind, Read, Seek};
use std::num::NonZeroU32;

use super::{AnimationLoops, MediaError};

const EXTENSION: u8 = 0x21;
const IMAGE: u8 = 0x2C;
const APPLICATION: u8 = 0xFF;
const LOOPING_APPLICATIONS: [&[u8; 11]; 2] = [b"NETSCAPE2.0", b"ANIMEXTS1.0"];

enum Walk {
    Ended,
    Repeats(u16),
}

fn read_error(error: std::io::Error) -> MediaError {
    MediaError::Decode(format!("read gif blocks: {error}"))
}

fn exact(reader: &mut impl Read, buffer: &mut [u8]) -> Result<bool, MediaError> {
    match reader.read_exact(buffer) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == ErrorKind::UnexpectedEof => Ok(false),
        Err(error) => Err(read_error(error)),
    }
}

fn byte(reader: &mut impl Read) -> Result<Option<u8>, MediaError> {
    let mut value = [0];
    Ok(exact(reader, &mut value)?.then_some(value[0]))
}

fn color_table(reader: &mut impl Read, packed: u8) -> Result<bool, MediaError> {
    match packed & 0x80 {
        0 => Ok(true),
        _ => exact(reader, &mut vec![0; 3 << ((packed & 7) + 1)]),
    }
}

fn sub_blocks(reader: &mut impl Read) -> Result<bool, MediaError> {
    let mut block = [0; 255];
    loop {
        match byte(reader)? {
            None => return Ok(false),
            Some(0) => return Ok(true),
            Some(size) => {
                if !exact(reader, &mut block[..usize::from(size)])? {
                    return Ok(false);
                }
            }
        }
    }
}

fn application(reader: &mut impl Read) -> Result<Option<Walk>, MediaError> {
    let mut identifier = [0; 12];
    if !exact(reader, &mut identifier)? {
        return Ok(Some(Walk::Ended));
    }
    let looping = identifier[0] == 11
        && LOOPING_APPLICATIONS
            .iter()
            .any(|known| identifier[1..] == known[..]);
    if !looping {
        return Ok((!sub_blocks(reader)?).then_some(Walk::Ended));
    }
    let Some(size) = byte(reader)? else {
        return Ok(Some(Walk::Ended));
    };
    let mut data = vec![0; usize::from(size)];
    if !exact(reader, &mut data)? {
        return Ok(Some(Walk::Ended));
    }
    match (size, data.as_slice()) {
        (0, _) => Ok(None),
        (3, [1, low, high]) => Ok(Some(Walk::Repeats(u16::from_le_bytes([*low, *high])))),
        _ => Ok((!sub_blocks(reader)?).then_some(Walk::Ended)),
    }
}

fn walk(reader: &mut impl Read) -> Result<Walk, MediaError> {
    let mut screen = [0; 13];
    if !exact(reader, &mut screen)? || !color_table(reader, screen[10])? {
        return Ok(Walk::Ended);
    }
    loop {
        let continued = match byte(reader)? {
            Some(EXTENSION) => match byte(reader)? {
                Some(APPLICATION) => match application(reader)? {
                    Some(found) => return Ok(found),
                    None => true,
                },
                Some(_) => sub_blocks(reader)?,
                None => false,
            },
            Some(IMAGE) => {
                let mut descriptor = [0; 9];
                exact(reader, &mut descriptor)?
                    && color_table(reader, descriptor[8])?
                    && byte(reader)?.is_some()
                    && sub_blocks(reader)?
            }
            Some(_) | None => false,
        };
        if !continued {
            return Ok(Walk::Ended);
        }
    }
}

pub(super) fn gif_loops(reader: &mut (impl Read + Seek)) -> Result<AnimationLoops, MediaError> {
    let walked = walk(reader)?;
    reader.rewind().map_err(read_error)?;
    Ok(match walked {
        Walk::Ended => AnimationLoops::Count(NonZeroU32::MIN),
        Walk::Repeats(0) => AnimationLoops::Infinite,
        Walk::Repeats(repeats) => AnimationLoops::Count(
            NonZeroU32::new(u32::from(repeats) + 1).expect("invariant: one play plus repeats"),
        ),
    })
}
