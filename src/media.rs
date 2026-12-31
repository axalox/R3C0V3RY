//! Durée et image d'une vidéo, par Media Foundation, lues à la demande dans le
//! fichier supprimé.

use std::cell::RefCell;
use std::io::{Read, Seek, SeekFrom};

use image::{DynamicImage, RgbaImage};
use windows::Win32::Foundation::{E_NOTIMPL, S_OK, STG_E_ACCESSDENIED};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    ISequentialStream_Impl, IStream, IStream_Impl, LOCKTYPE, STATFLAG, STATSTG, STGC, STREAM_SEEK,
    STREAM_SEEK_CUR, STREAM_SEEK_END,
};
use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows_core::{GUID, HRESULT, HSTRING, Interface, implement, w};

use crate::preview::{self, Picture};
use crate::winrt;

const MAX_SIDE: u32 = 8192;
/// La première image est souvent noire : viser un peu plus loin (unités 100 ns).
const SEEK_LIMIT: u64 = 30_000_000;
const UNREADABLE: &str = "Média illisible : contenu abîmé, écrasé ou codec absent de Windows.";

pub trait Source: Read + Seek + Send {}
impl<T: Read + Seek + Send> Source for T {}

/// Présente une source Rust à Windows.
#[implement(IStream)]
struct Stream {
    source: RefCell<Box<dyn Source>>,
    size: u64,
}

impl ISequentialStream_Impl for Stream_Impl {
    fn Read(&self, pv: *mut core::ffi::c_void, cb: u32, pcbread: *mut u32) -> HRESULT {
        let Ok(mut source) = self.source.try_borrow_mut() else {
            return STG_E_ACCESSDENIED;
        };
        // Sûr : l'appelant fournit `cb` octets inscriptibles.
        let out = unsafe { std::slice::from_raw_parts_mut(pv.cast::<u8>(), cb as usize) };
        let mut done = 0;
        while done < out.len() {
            match source.read(&mut out[done..]) {
                Ok(0) => break,
                Ok(n) => done += n,
                Err(_) => return STG_E_ACCESSDENIED,
            }
        }
        if !pcbread.is_null() {
            unsafe { *pcbread = done as u32 };
        }
        S_OK
    }

    fn Write(&self, _: *const core::ffi::c_void, _: u32, _: *mut u32) -> HRESULT {
        STG_E_ACCESSDENIED
    }
}

impl IStream_Impl for Stream_Impl {
    fn Seek(&self, by: i64, from: STREAM_SEEK, new: *mut u64) -> windows_core::Result<()> {
        let to = match from {
            STREAM_SEEK_CUR => SeekFrom::Current(by),
            STREAM_SEEK_END => SeekFrom::End(by),
            _ => SeekFrom::Start(by as u64),
        };
        let position = self
            .source
            .try_borrow_mut()
            .ok()
            .and_then(|mut s| s.seek(to).ok())
            .ok_or(STG_E_ACCESSDENIED)?;
        if !new.is_null() {
            unsafe { *new = position };
        }
        Ok(())
    }

    fn Stat(&self, out: *mut STATSTG, _: &STATFLAG) -> windows_core::Result<()> {
        unsafe {
            out.write(STATSTG {
                cbSize: self.size,
                ..Default::default()
            });
        }
        Ok(())
    }

    fn SetSize(&self, _: u64) -> windows_core::Result<()> {
        Err(STG_E_ACCESSDENIED.into())
    }

    fn CopyTo(
        &self,
        _: windows_core::Ref<IStream>,
        _: u64,
        _: *mut u64,
        _: *mut u64,
    ) -> windows_core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Commit(&self, _: &STGC) -> windows_core::Result<()> {
        Ok(())
    }

    fn Revert(&self) -> windows_core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn LockRegion(&self, _: u64, _: u64, _: &LOCKTYPE) -> windows_core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn UnlockRegion(&self, _: u64, _: u64, _: u32) -> windows_core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Clone(&self) -> windows_core::Result<IStream> {
        Err(E_NOTIMPL.into())
    }
}

/// Les éditions « N » de Windows n'ont pas Media Foundation : les bibliothèques
/// sont chargées à la demande (voir `build.rs`), après ce contrôle.
fn available() -> bool {
    [w!("mfplat.dll"), w!("mfreadwrite.dll")]
        .into_iter()
        .all(|name| unsafe { LoadLibraryExW(name, None, LOAD_LIBRARY_SEARCH_SYSTEM32) }.is_ok())
}

pub struct Media {
    /// Durée en secondes.
    pub seconds: u64,
    /// Une image de la vidéo ; absente pour un son.
    pub frame: Option<Picture>,
}

/// `content_type` aide Windows à choisir l'analyseur du format.
pub fn probe(
    source: Box<dyn Source>,
    size: u64,
    content_type: &str,
    video: bool,
) -> Result<Media, String> {
    if !available() {
        return Err("Lecture des médias absente de cette édition de Windows.".into());
    }
    winrt::initialize();
    unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE) }.map_err(|_| UNREADABLE.to_string())?;
    let media = read(source, size, content_type, video);
    let _ = unsafe { MFShutdown() };
    media.map_err(|_| UNREADABLE.to_string())
}

fn read(
    source: Box<dyn Source>,
    size: u64,
    content_type: &str,
    video: bool,
) -> windows_core::Result<Media> {
    unsafe {
        let stream: IStream = Stream {
            source: RefCell::new(source),
            size,
        }
        .into();
        let bytes = MFCreateMFByteStreamOnStream(&stream)?;
        bytes
            .cast::<IMFAttributes>()?
            .SetString(&MF_BYTESTREAM_CONTENT_TYPE, &HSTRING::from(content_type))?;
        let mut attributes = None;
        MFCreateAttributes(&mut attributes, 1)?;
        let attributes = attributes.ok_or(E_NOTIMPL)?;
        attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
        let reader = MFCreateSourceReaderFromByteStream(&bytes, &attributes)?;
        let duration = reader
            .GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
            .and_then(|value| u64::try_from(&value))
            .unwrap_or(0);
        let frame = if video {
            Some(frame(&reader, duration)?)
        } else {
            // Refuser un fichier sans piste audio lisible.
            reader.GetNativeMediaType(MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32, 0)?;
            None
        };
        Ok(Media {
            seconds: duration / 10_000_000,
            frame,
        })
    }
}

fn pair(value: u64) -> (u32, u32) {
    ((value >> 32) as u32, value as u32)
}

unsafe fn frame(reader: &IMFSourceReader, duration: u64) -> windows_core::Result<Picture> {
    let stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    let failed = || windows_core::Error::from(E_NOTIMPL);
    unsafe {
        let native = reader.GetNativeMediaType(stream, 0)?;
        let rotation = native.GetUINT32(&MF_MT_VIDEO_ROTATION).unwrap_or(0);
        // Taille affichée : le décodeur arrondit à des multiples de 16.
        let shown = pair(native.GetUINT64(&MF_MT_FRAME_SIZE)?);
        let (width, height) = shown;
        if width > MAX_SIDE || height > MAX_SIDE {
            return Err(failed());
        }
        let wanted = MFCreateMediaType()?;
        wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        wanted.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        reader.SetCurrentMediaType(stream, None, &wanted)?;
        // Sans accès direct, la première image convient.
        let at = (duration / 10).min(SEEK_LIMIT) as i64;
        let _ = reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(at));
        let mut sample = None;
        for _ in 0..100 {
            let mut flags = 0;
            reader.ReadSample(stream, 0, None, Some(&mut flags), None, Some(&mut sample))?;
            if sample.is_some() || flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
        }
        let sample: IMFSample = sample.ok_or_else(failed)?;
        let current = reader.GetCurrentMediaType(stream)?;
        let (width, height) = pair(current.GetUINT64(&MF_MT_FRAME_SIZE)?);
        if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
            return Err(failed());
        }
        // Pas négatif : lignes stockées de bas en haut.
        let stride = current
            .GetUINT32(&MF_MT_DEFAULT_STRIDE)
            .map_or(width as i32 * 4, |s| s as i32);
        let buffer = sample.ConvertToContiguousBuffer()?;
        let mut data = std::ptr::null_mut();
        let mut length = 0;
        buffer.Lock(&mut data, None, Some(&mut length))?;
        let bytes = std::slice::from_raw_parts(data, length as usize);
        let image = rgba(bytes, width, height, stride);
        buffer.Unlock()?;
        let image = DynamicImage::ImageRgba8(image.ok_or_else(failed)?);
        let image = image.crop_imm(0, 0, shown.0, shown.1);
        let upright = match rotation {
            90 => image.rotate90(),
            180 => image.rotate180(),
            270 => image.rotate270(),
            _ => image,
        };
        Ok(preview::reduce(upright))
    }
}

/// Lignes BGRX de Windows vers une image RGBA opaque.
pub fn rgba(bytes: &[u8], width: u32, height: u32, stride: i32) -> Option<RgbaImage> {
    let row = width as usize * 4;
    let step = stride.unsigned_abs() as usize;
    let needed = step.checked_mul((height as usize).checked_sub(1)?)? + row;
    if step < row || bytes.len() < needed {
        return None;
    }
    let mut pixels = Vec::with_capacity(row * height as usize);
    for y in 0..height as usize {
        let line = if stride < 0 {
            height as usize - 1 - y
        } else {
            y
        };
        for pixel in bytes[line * step..][..row].as_chunks::<4>().0 {
            pixels.extend_from_slice(&[pixel[2], pixel[1], pixel[0], 255]);
        }
    }
    RgbaImage::from_raw(width, height, pixels)
}
