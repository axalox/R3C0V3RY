//! Disques et partitions vus par Windows.

use std::ffi::c_void;
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;

use super::{SMALLEST, Span};
use crate::le::{u32_at, u64_at};

const GET_DRIVE_LAYOUT: u32 = 0x0007_0050;
const GET_LENGTH: u32 = 0x0007_405C;
const GET_GEOMETRY: u32 = 0x0007_00A0;
const GET_VOLUME_EXTENTS: u32 = 0x0056_0000;
const HEADER: usize = 48;
const RECORD: usize = 144;
const MAX_DISKS: u32 = 32;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn DeviceIoControl(
        device: *mut c_void,
        code: u32,
        input: *const c_void,
        input_len: u32,
        output: *mut u8,
        output_len: u32,
        returned: *mut u32,
        overlapped: *mut c_void,
    ) -> i32;
}

fn control(file: &File, code: u32, output: &mut [u8]) -> io::Result<()> {
    let mut returned = 0;
    // SAFETY: descripteur ouvert, sortie de la longueur annoncée, sans entrée.
    let ok = unsafe {
        DeviceIoControl(
            file.as_raw_handle().cast(),
            code,
            std::ptr::null(),
            0,
            output.as_mut_ptr(),
            output.len() as u32,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Ouverture sans droit d'accès : suffit pour interroger, sans administrateur.
fn query(path: &str) -> io::Result<File> {
    OpenOptions::new().access_mode(0).open(path)
}

/// Partitions décrites par `DRIVE_LAYOUT_INFORMATION_EX`, avec leur numéro.
pub fn parse_layout(data: &[u8], disk: u32) -> Vec<(u32, Span)> {
    let count = u32_at(data, 4).unwrap_or(0) as usize;
    (0..count.min(data.len() / RECORD))
        .filter_map(|i| {
            let record = data.get(HEADER + i * RECORD..HEADER + (i + 1) * RECORD)?;
            let span = Span {
                disk,
                offset: u64_at(record, 8)?,
                length: u64_at(record, 16)?,
            };
            let number = u32_at(record, 24)?;
            (number != 0 && span.length >= SMALLEST).then_some((number, span))
        })
        .collect()
}

pub fn all() -> Vec<(u32, Span)> {
    let mut data = vec![0; HEADER + 128 * RECORD];
    (0..MAX_DISKS)
        .filter_map(|disk| Some((disk, query(&format!("\\\\.\\PhysicalDrive{disk}")).ok()?)))
        .flat_map(
            |(disk, file)| match control(&file, GET_DRIVE_LAYOUT, &mut data) {
                Ok(()) => parse_layout(&data, disk),
                Err(_) => Vec::new(),
            },
        )
        .collect()
}

/// Disques physiques et leur taille.
pub fn disks() -> Vec<(u32, u64)> {
    (0..MAX_DISKS)
        .filter_map(|disk| {
            let file = query(&format!("\\\\.\\PhysicalDrive{disk}")).ok()?;
            let mut data = [0; 256];
            control(&file, GET_GEOMETRY, &mut data).ok()?;
            Some((disk, u64_at(&data, 24)?))
        })
        .filter(|&(_, size)| size >= SMALLEST)
        .collect()
}

/// Plages occupées par le volume `name` (`\\.\X:` ou `\\?\Volume{…}`).
pub fn spans_of(name: &str) -> io::Result<Vec<Span>> {
    let mut data = [0; 8 + 16 * 24];
    control(&query(name)?, GET_VOLUME_EXTENTS, &mut data)?;
    let count = u32_at(&data, 0).unwrap_or(0) as usize;
    Ok((0..count.min(16))
        .filter_map(|i| {
            let at = 8 + i * 24;
            Some(Span {
                disk: u32_at(&data, at)?,
                offset: u64_at(&data, at + 8)?,
                length: u64_at(&data, at + 16)?,
            })
        })
        .collect())
}

/// Taille d'un volume ouvert en lecture.
pub fn length_of(volume: &File) -> io::Result<u64> {
    let mut data = [0; 8];
    control(volume, GET_LENGTH, &mut data)?;
    Ok(u64::from_le_bytes(data))
}
