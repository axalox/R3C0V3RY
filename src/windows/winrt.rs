//! Accès communs aux API Windows de prévisualisation : tout reste en mémoire.

use windows::Storage::Streams::{DataWriter, InMemoryRandomAccessStream};
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};

/// À appeler sur le fil de travail avant toute API WinRT ou COM.
pub fn initialize() {
    // Un fil déjà initialisé reste utilisable.
    let _ = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
}

/// Copie `bytes` dans un flux en mémoire, placé au début.
pub fn memory_stream(bytes: &[u8]) -> windows_core::Result<InMemoryRandomAccessStream> {
    let stream = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::CreateDataWriter(&stream.GetOutputStreamAt(0)?)?;
    writer.WriteBytes(bytes)?;
    writer.StoreAsync()?.join()?;
    writer.DetachStream()?;
    stream.Seek(0)?;
    Ok(stream)
}
