//! Première page d'un PDF, rendue par le moteur de Windows.

use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
use windows::Storage::Streams::{DataReader, InMemoryRandomAccessStream};
use windows_core::HRESULT;

use crate::preview::{self, Picture};
use crate::winrt;

const SHOWN_SIDE: f32 = 1024.;
/// `HRESULT_FROM_WIN32(ERROR_WRONG_PASSWORD)`.
const WRONG_PASSWORD: HRESULT = HRESULT(0x8007_052B_u32 as i32);

pub struct Page {
    pub picture: Picture,
    pub pages: u32,
}

fn render(bytes: &[u8]) -> windows_core::Result<(Vec<u8>, u32)> {
    winrt::initialize();
    let stream = winrt::memory_stream(bytes)?;
    let document = PdfDocument::LoadFromStreamAsync(&stream)?.join()?;
    let page = document.GetPage(0)?;
    let size = page.Size()?;
    let scale = SHOWN_SIDE / size.Width.max(size.Height).max(1.);
    let options = PdfPageRenderOptions::new()?;
    options.SetDestinationWidth((size.Width * scale).max(1.) as u32)?;
    options.SetDestinationHeight((size.Height * scale).max(1.) as u32)?;
    let rendered = InMemoryRandomAccessStream::new()?;
    page.RenderWithOptionsToStreamAsync(&rendered, &options)?
        .join()?;
    // Une page tient largement dans 32 bits.
    let length = rendered.Size()? as u32;
    let reader = DataReader::CreateDataReader(&rendered.GetInputStreamAt(0)?)?;
    reader.LoadAsync(length)?.join()?;
    let mut image = vec![0; length as usize];
    reader.ReadBytes(&mut image)?;
    Ok((image, document.PageCount()?))
}

pub fn first_page(bytes: &[u8]) -> Result<Page, String> {
    let (image, pages) = render(bytes).map_err(|e| {
        if e.code() == WRONG_PASSWORD {
            "PDF protégé par mot de passe.".to_string()
        } else {
            "PDF illisible : contenu abîmé ou écrasé.".to_string()
        }
    })?;
    Ok(Page {
        picture: preview::picture(&image)?,
        pages,
    })
}
