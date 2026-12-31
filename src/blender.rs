//! Fichiers Blender : la vignette enregistrée avec le fichier, sinon les noms
//! des scènes, objets et matériaux. La géométrie, dont l'organisation change
//! d'une version à l'autre, n'est pas lue.

use std::io::{self, BufReader, Read};
use std::sync::atomic::{AtomicBool, Ordering};

use image::{DynamicImage, RgbaImage};
use ruzstd::decoding::{FrameDecoder, StreamingDecoder};

use crate::craft::Content;
use crate::markup::{Out, TEXT_LIMIT};
use crate::office::finish;
use crate::preview;

/// Octets décompressés parcourus au plus.
const FILE_LIMIT: u64 = 512 * 1024 * 1024;
const MAX_SIDE: i32 = 1024;

fn damaged<E>(_: E) -> String {
    "Fichier Blender illisible : contenu abîmé ou écrasé.".into()
}

/// Blender écrit plusieurs trames zstd à la suite, et une trame à sauter.
struct Frames<R: Read> {
    source: Option<R>,
    frame: Option<Box<StreamingDecoder<Chained<R>, FrameDecoder>>>,
}

/// La source, précédée de son numéro magique déjà lu.
struct Chained<R> {
    magic: io::Cursor<[u8; 4]>,
    source: R,
}

impl<R: Read> Read for Chained<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self.magic.read(buffer)? {
            0 => self.source.read(buffer),
            read => Ok(read),
        }
    }
}

impl<R: Read> Read for Frames<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            if let Some(frame) = &mut self.frame {
                let read = frame.read(buffer)?;
                if read > 0 || buffer.is_empty() {
                    return Ok(read);
                }
                self.source = self.frame.take().map(|f| f.into_inner().source);
            }
            let Some(mut source) = self.source.take() else {
                return Ok(0);
            };
            let mut magic = [0; 4];
            if source.read_exact(&mut magic).is_err() {
                return Ok(0);
            }
            // Les trames à sauter ont un numéro entre 0x184D2A50 et 0x184D2A5F.
            if u32::from_le_bytes(magic) & 0xFFFF_FFF0 == 0x184D_2A50 {
                let mut length = [0; 4];
                source.read_exact(&mut length)?;
                let length = u64::from(u32::from_le_bytes(length));
                io::copy(&mut (&mut source).take(length), &mut io::sink())?;
                self.source = Some(source);
                continue;
            }
            let chained = Chained {
                magic: io::Cursor::new(magic),
                source,
            };
            let frame =
                StreamingDecoder::new(chained).map_err(|e| io::Error::other(e.to_string()))?;
            self.frame = Some(Box::new(frame));
        }
    }
}

struct Header {
    /// Taille d'un pointeur.
    pointer: usize,
    big_endian: bool,
    /// Format à gros blocs, depuis Blender 5.0.
    large: bool,
}

impl Header {
    fn read(source: &mut impl Read) -> Result<Header, String> {
        let mut start = [0; 12];
        source.read_exact(&mut start).map_err(damaged)?;
        if &start[..7] != b"BLENDER" {
            return Err(damaged(()));
        }
        if start[7].is_ascii_digit() {
            // « BLENDER17-01v0503 »
            source.read_exact(&mut [0; 5]).map_err(damaged)?;
            return Ok(Header {
                pointer: 8,
                big_endian: false,
                large: true,
            });
        }
        Ok(Header {
            pointer: if start[7] == b'_' { 4 } else { 8 },
            big_endian: start[8] == b'V',
            large: false,
        })
    }

    fn number(&self, bytes: &[u8]) -> u64 {
        let fold = |n: u64, b: &u8| n << 8 | u64::from(*b);
        if self.big_endian {
            bytes.iter().fold(0, fold)
        } else {
            bytes.iter().rev().fold(0, fold)
        }
    }

    /// Code et longueur du bloc suivant, `None` à la fin.
    fn block(&self, source: &mut impl Read) -> Option<([u8; 4], u64)> {
        let mut head = [0; 32];
        let size = match (self.large, self.pointer) {
            (true, _) => 32,
            (false, pointer) => 16 + pointer,
        };
        source.read_exact(&mut head[..size]).ok()?;
        let code = [head[0], head[1], head[2], head[3]];
        let length = if self.large {
            self.number(&head[16..24])
        } else {
            self.number(&head[4..8])
        };
        (&code != b"ENDB").then_some((code, length))
    }
}

/// Lignes de la vignette de bas en haut.
fn thumbnail(header: &Header, data: &[u8]) -> Option<Content> {
    let width = i32::try_from(header.number(data.get(..4)?)).ok()?;
    let height = i32::try_from(header.number(data.get(4..8)?)).ok()?;
    if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) {
        return None;
    }
    let row = width as usize * 4;
    let pixels = data.get(8..8 + row * height as usize)?;
    let flipped: Vec<u8> = pixels.chunks_exact(row).rev().flatten().copied().collect();
    let image = RgbaImage::from_raw(width as u32, height as u32, flipped)?;
    let picture = preview::reduce(DynamicImage::ImageRgba8(image));
    let note = format!("Vignette enregistrée par Blender · {width} × {height} pixels");
    Some(Content::Image(picture, note))
}

/// Le nom d'un bloc de donnée, précédé dans le fichier de ses deux lettres de
/// type, après quelques pointeurs dont le nombre dépend de la version.
fn name(header: &Header, code: &[u8], data: &[u8]) -> Option<String> {
    (4..=6).find_map(|pointers| {
        let rest = data.get(pointers * header.pointer..)?;
        let rest = rest.strip_prefix(code)?;
        let end = rest.iter().take(256).position(|&b| b == 0)?;
        let name = std::str::from_utf8(&rest[..end]).ok()?;
        (!name.is_empty() && !name.chars().any(char::is_control)).then(|| name.to_string())
    })
}

fn blocks(source: impl Read, cancel: &AtomicBool) -> Result<Content, String> {
    let mut source = BufReader::new(source.take(FILE_LIMIT));
    let header = Header::read(&mut source)?;
    let mut out = Out::default();
    while let Some((code, length)) = header.block(&mut source) {
        if cancel.load(Ordering::Relaxed) {
            return Err(damaged(()));
        }
        let label = match &code {
            b"TEST" => "",
            b"SC\0\0" => "Scène : ",
            b"OB\0\0" => "Objet : ",
            b"MA\0\0" => "Matériau : ",
            _ => {
                let skipped = io::copy(&mut (&mut source).take(length), &mut io::sink());
                match skipped {
                    Ok(n) if n == length => continue,
                    _ => {
                        out.cut = true;
                        break;
                    }
                }
            }
        };
        let wanted = if &code == b"TEST" {
            8 + 4 * (MAX_SIDE as u64).pow(2)
        } else {
            512
        };
        let mut data = Vec::new();
        let taken = (&mut source)
            .take(length.min(wanted))
            .read_to_end(&mut data);
        let rest = length.saturating_sub(wanted);
        let skipped = io::copy(&mut (&mut source).take(rest), &mut io::sink());
        if taken.is_err() || skipped.is_err() {
            out.cut = true;
            break;
        }
        if &code == b"TEST" {
            if let Some(content) = thumbnail(&header, &data) {
                return Ok(content);
            }
        } else if out.text.len() >= TEXT_LIMIT {
            out.cut = true;
        } else if let Some(name) = name(&header, &code[..2], &data) {
            out.text.push_str(&format!("{label}{name}\n"));
        }
    }
    if out.text.is_empty() {
        return Err("Ce fichier Blender ne contient ni vignette ni nom lisible.".into());
    }
    finish(out).map(Content::Text)
}

pub fn show(mut reader: impl Read, cancel: &AtomicBool) -> Result<Content, String> {
    let mut magic = [0; 4];
    reader.read_exact(&mut magic).map_err(damaged)?;
    let whole = io::Cursor::new(magic).chain(reader);
    match magic {
        [0x28, 0xB5, 0x2F, 0xFD] => blocks(
            Frames {
                source: Some(BufReader::new(whole)),
                frame: None,
            },
            cancel,
        ),
        [0x1F, 0x8B, ..] => blocks(flate2::read::MultiGzDecoder::new(whole), cancel),
        _ => blocks(whole, cancel),
    }
}
