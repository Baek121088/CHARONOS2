use filmcraft_media::ByteReader;
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
    sync::{Arc, Mutex},
};

const MAGIC: &[u8; 8] = b"FRVMPK01";
const MAX_ENTRIES: u64 = 262_144;
const COPY_BUFFER: usize = 1024 * 1024;

#[derive(Clone)]
pub struct Segment {
    file: Arc<Mutex<File>>,
    start: u64,
    length: u64,
}

impl ByteReader for Segment {
    fn len(&self) -> u64 {
        self.length
    }

    fn read_at(&self, offset: u64, buffer: &mut [u8]) -> io::Result<()> {
        if offset > self.length || buffer.len() as u64 > self.length - offset {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let mut file = self
            .file
            .lock()
            .map_err(|_| io::Error::other("FRVM package reader"))?;
        file.seek(SeekFrom::Start(self.start + offset))?;
        file.read_exact(buffer)
    }
}

pub fn read(path: &Path, metadata_limit: u64) -> io::Result<(Vec<u8>, Vec<Segment>)> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    let mut magic = [0; 8];
    let packed = length >= 8 && {
        file.read_exact(&mut magic)?;
        &magic == MAGIC
    };
    if !packed {
        file.rewind()?;
        let length = checked_length(length, metadata_limit)?;
        let mut data = vec![0; length];
        file.read_exact(&mut data)?;
        return Ok((data, Vec::new()));
    }

    let document_length = checked_length(read_u64(&mut file)?, metadata_limit)?;
    let entries = checked_length(read_u64(&mut file)?, MAX_ENTRIES)?;
    if document_length as u64 > length.saturating_sub(24) {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let mut data = vec![0; document_length];
    file.read_exact(&mut data)?;
    let mut ranges = Vec::with_capacity(entries);
    for _ in 0..entries {
        let size = read_u64(&mut file)?;
        let start = file.stream_position()?;
        if size == 0 || size > length.saturating_sub(start) {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        ranges.push((start, size));
        file.seek(SeekFrom::Start(start + size))?;
    }
    if file.stream_position()? != length {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid FRVM package length",
        ));
    }
    let file = Arc::new(Mutex::new(file));
    let segments = ranges
        .into_iter()
        .map(|(start, length)| Segment {
            file: file.clone(),
            start,
            length,
        })
        .collect();
    Ok((data, segments))
}

pub fn write(file: &mut File, document: &[u8], media: &[Arc<dyn ByteReader>]) -> io::Result<()> {
    file.write_all(MAGIC)?;
    file.write_all(&(document.len() as u64).to_le_bytes())?;
    file.write_all(&(media.len() as u64).to_le_bytes())?;
    file.write_all(document)?;
    let mut buffer = vec![0; COPY_BUFFER];
    for input in media {
        let length = input.len();
        if length == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        file.write_all(&length.to_le_bytes())?;
        let mut offset = 0;
        while offset < length {
            let count = (length - offset).min(buffer.len() as u64) as usize;
            input.read_at(offset, &mut buffer[..count])?;
            file.write_all(&buffer[..count])?;
            offset += count as u64;
        }
    }
    Ok(())
}

fn read_u64(file: &mut File) -> io::Result<u64> {
    let mut bytes = [0; 8];
    file.read_exact(&mut bytes)?;
    Ok(u64::from_le_bytes(bytes))
}

fn checked_length(length: u64, limit: u64) -> io::Result<usize> {
    if length > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "FRVM data exceeds the supported size",
        ));
    }
    Ok(length as usize)
}
