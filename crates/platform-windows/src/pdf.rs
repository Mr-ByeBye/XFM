use super::media::{self, Runtime};
use std::path::Path;
use windows::{
    Data::Pdf::{PdfDocument, PdfPageRenderOptions},
    Storage::Streams::InMemoryRandomAccessStream,
    core::Interface,
};
use xfm_platform::{PDF_MAX_EDGE, PdfPreview, PreviewBitmap};

pub(super) fn extract(path: &Path, cancel: &std::sync::atomic::AtomicBool) -> Option<String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::Storage::IndexServer::*,
        core::{PCWSTR, PWSTR},
    };
    let _runtime = Runtime::new().ok()?;
    if !super::preview::access(path).readable() {
        return None;
    }
    let name: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    use windows::Win32::{
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, STGM_SHARE_DENY_NONE},
        UI::Shell::{PropertiesSystem::IInitializeWithStream, SHCreateStreamOnFileEx},
    };
    // Windows.Data.Pdf 的过滤器实现 IInitializeWithStream 而非 IPersistFile.
    // 只在当前 MTA 中使用系统过滤器和只读流, 在 Runtime 释放前销毁全部 COM 引用.
    unsafe {
        let stream = SHCreateStreamOnFileEx(
            PCWSTR(name.as_ptr()),
            STGM_SHARE_DENY_NONE.0,
            0,
            false,
            None,
        )
        .ok()?;
        let clsid = windows::core::GUID::from_u128(0x6c337b26_3e38_4f98_813b_fba18bab64f5);
        let filter: IFilter = CoCreateInstance(&clsid, None, CLSCTX_INPROC_SERVER).ok()?;
        filter
            .cast::<IInitializeWithStream>()
            .ok()?
            .Initialize(&stream, 0)
            .ok()?;
        let mut flags = 0;
        if filter.Init(
            (IFILTER_INIT_CANON_SPACES.0 | IFILTER_INIT_DISABLE_EMBEDDED.0) as u32,
            &[],
            &mut flags,
        ) < 0
        {
            return None;
        }
        let mut result = String::new();
        let mut buf = [0u16; 4096];
        for _ in 0..32768 {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                return None;
            }
            let mut chunk = STAT_CHUNK::default();
            if filter.GetChunk(&mut chunk) < 0 {
                break;
            }
            if chunk.flags.0 & CHUNK_TEXT.0 == 0 {
                continue;
            }
            loop {
                if result.len() >= 4 * 1024 * 1024
                    || cancel.load(std::sync::atomic::Ordering::Relaxed)
                {
                    return None;
                }
                let mut n = buf.len() as u32;
                let hr = filter.GetText(&mut n, PWSTR(buf.as_mut_ptr()));
                if hr < 0 || n == 0 {
                    break;
                }
                result.push_str(&String::from_utf16_lossy(buf.get(..n as usize)?));
                if hr == FILTER_S_LAST_TEXT.0 {
                    break;
                }
            }
            result.push('\n');
        }
        (!result.trim().is_empty()).then_some(result)
    }
}
struct Document {
    pdf: PdfDocument,
    count: u32,
    _runtime: Runtime,
}

pub(super) fn open(path: &Path) -> Option<Box<dyn PdfPreview>> {
    let runtime = Runtime::new().ok()?;
    let file = media::preview_file(path).ok()?;
    let source = file.OpenReadAsync().ok()?.get().ok()?;
    if source.Size().ok()? > 128 * 1024 * 1024 {
        return None;
    }
    let pdf = PdfDocument::LoadFromStreamAsync(&source).ok()?.get().ok()?;
    let count = pdf.PageCount().ok()?;
    if count == 0 {
        return None;
    }
    Some(Box::new(Document {
        pdf,
        count,
        _runtime: runtime,
    }))
}

impl PdfPreview for Document {
    fn count(&self) -> u32 {
        self.count
    }
    fn page(&self, index: u32, edge: u32) -> Option<PreviewBitmap> {
        if index >= self.count || !(1..=PDF_MAX_EDGE).contains(&edge) {
            return None;
        }
        let page = self.pdf.GetPage(index).ok()?;
        let bitmap = (|| {
            let size = page.Size().ok()?;
            if !size.Width.is_finite()
                || !size.Height.is_finite()
                || size.Width <= 0.
                || size.Height <= 0.
            {
                return None;
            }
            let options = PdfPageRenderOptions::new().ok()?;
            let scale = edge as f32 / size.Width.max(size.Height);
            options
                .SetDestinationWidth((size.Width * scale).round().clamp(1., edge as f32) as u32)
                .ok()?;
            options
                .SetDestinationHeight((size.Height * scale).round().clamp(1., edge as f32) as u32)
                .ok()?;
            let stream = InMemoryRandomAccessStream::new().ok()?;
            page.RenderWithOptionsToStreamAsync(&stream, &options)
                .ok()?
                .get()
                .ok()?;
            let bytes = media::bytes(&stream.cast().ok()?, 20 * 1024 * 1024)?;
            let mut frame = super::preview::decode(&bytes, edge)?;
            frame.source = (
                size.Width.round().max(1.) as u32,
                size.Height.round().max(1.) as u32,
            );
            Some(frame)
        })();
        let _ = page.Close();
        bitmap
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "需要 Windows PDF 文本过滤器"]
    fn extract_real_pdf_text() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("合同 文本.pdf");
        let text = "BT /F1 16 Tf 60 600 Td (xfm_keyword) Tj ET";
        let parts = [
            "<< /Type /Catalog /Pages 2 0 R >>",
            "<< /Type /Pages /Count 1 /Kids [3 0 R] >>",
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 4 0 R >> >> /Contents 5 0 R >>",
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
            &format!("<< /Length {} >>\nstream\n{text}\nendstream", text.len()),
        ];
        let mut pdf = String::from("%PDF-1.4\n");
        let mut table = String::from("xref\n0 6\n0000000000 65535 f \n");
        for (n, part) in parts.iter().enumerate() {
            table.push_str(&format!("{:010} 00000 n \n", pdf.len()));
            pdf.push_str(&format!("{} 0 obj\n{part}\nendobj\n", n + 1))
        }
        pdf.push_str(&format!(
            "{table}trailer\n<< /Root 1 0 R /Size 6 >>\nstartxref\n{}\n%%EOF\n",
            pdf.len()
        ));
        std::fs::write(&path, pdf).unwrap();
        assert!(
            super::extract(&path, &std::sync::atomic::AtomicBool::new(false))
                .unwrap()
                .contains("xfm_keyword")
        )
    }
    #[test]
    fn two_pages_keep_aspect_and_reject_out_of_range() {
        use std::io::Write;
        let mut pdf = String::from("%PDF-1.4\n");
        let mut offsets = Vec::new();
        for (i, item) in [
            "/Type /Catalog /Pages 2 0 R",
            "/Type /Pages /Kids [3 0 R 4 0 R] /Count 2",
            "/Type /Page /Parent 2 0 R /Resources << >> /MediaBox [0 0 100 200]",
            "/Type /Page /Parent 2 0 R /Resources << >> /MediaBox [0 0 200 100]",
        ]
        .iter()
        .enumerate()
        {
            offsets.push(pdf.len());
            pdf.push_str(&format!("{} 0 obj\n<< {item} >>\nendobj\n", i + 1));
        }
        let xref = pdf.len();
        pdf.push_str("xref\n0 5\n0000000000 65535 f \n");
        for off in offsets {
            pdf.push_str(&format!("{off:010} 00000 n \n"));
        }
        pdf.push_str(&format!(
            "trailer\n<< /Size 5 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n"
        ));
        let root = tempfile::tempdir().unwrap();
        let file = root.path().join("预览样本.pdf");
        std::fs::File::create_new(&file)
            .unwrap()
            .write_all(pdf.as_bytes())
            .unwrap();
        let doc = open(&file).unwrap();
        assert_eq!(doc.count(), 2);
        let portrait = doc.page(0, 2048).unwrap();
        let landscape = doc.page(1, 512).unwrap();
        assert_eq!((portrait.width, portrait.height), (1024, 2048));
        assert_eq!((landscape.width, landscape.height), (512, 256));
        assert_eq!(doc.page(0, 256).unwrap().source, portrait.source);
        assert_eq!(portrait.source, (landscape.source.1, landscape.source.0));
        assert!(doc.page(2, 512).is_none());
        assert!(doc.page(0, 0).is_none());
        assert!(doc.page(0, PDF_MAX_EDGE + 1).is_none());
        drop(doc);
        std::fs::remove_file(file).unwrap();
    }
}
