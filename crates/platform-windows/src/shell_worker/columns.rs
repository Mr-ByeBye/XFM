//! 仅在受限的 Shell 工作进程读取属性, 结果用于显示, 不作身份验证
use super::*;
use windows::{
    Win32::{
        Foundation::PROPERTYKEY,
        Security::Cryptography::*,
        Storage::FileSystem::GetShortPathNameW,
        System::Com::{
            COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize,
            StructuredStorage::PropVariantClear,
        },
        UI::Shell::PropertiesSystem::*,
    },
    core::PCWSTR,
};
pub(super) const COLUMNS: u8 = 16;
pub(crate) fn get(path: &std::path::Path, keys: &[&str]) -> Option<Vec<(String, String)>> {
    if keys.is_empty() {
        return Some(vec![]);
    }
    let mut frame = vec![COLUMNS];
    write_frame(&mut frame, &serde_json::to_vec(keys).ok()?).ok()?;
    frame.extend(path.as_os_str().encode_wide().flat_map(u16::to_le_bytes));
    serde_json::from_slice(&process::LINKS.call(frame).ok()?).ok()
}

pub(super) fn respond(mut data: &[u8]) -> Option<Vec<u8>> {
    let keys: Vec<String> = serde_json::from_slice(&read_frame(&mut data).ok()?).ok()?;
    let path = PathBuf::from(wide(data)?);
    if keys.len() > 192 || !crate::preview::local(&path) {
        return None;
    }
    let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // 在同一 STA 内创建和释放属性存储, 调用期间路径和输出缓冲区始终存活
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().ok()?;
        let props: Option<IPropertyStore> =
            SHGetPropertyStoreFromParsingName(PCWSTR(path.as_ptr()), None, GPS_BESTEFFORT).ok();
        let mut out = Vec::new();
        for key in keys {
            let mut buf = [0u16; 1024];
            let text = match key.as_str() {
                "Signer" => signer(&path),
                "ShortName" => {
                    let n = GetShortPathNameW(PCWSTR(path.as_ptr()), Some(&mut buf)) as usize;
                    buf.get(..n).filter(|s| !s.is_empty()).map(|s| {
                        String::from_utf16_lossy(s)
                            .rsplit('\\')
                            .next()
                            .unwrap_or_default()
                            .to_owned()
                    })
                }
                _ if key.starts_with("System.") && key.len() < 100 => {
                    let mut k = PROPERTYKEY::default();
                    let name: Vec<u16> = key.encode_utf16().chain([0]).collect();
                    if PSGetPropertyKeyFromName(PCWSTR(name.as_ptr()), &mut k).is_err() {
                        continue;
                    }
                    let Some(mut v) = props.as_ref().and_then(|p| p.GetValue(&k).ok()) else {
                        continue;
                    };
                    let ok = PSFormatForDisplay(&k, &v, PDFF_DEFAULT, &mut buf).is_ok();
                    let _ = PropVariantClear(&mut v);
                    ok.then(|| {
                        String::from_utf16_lossy(
                            &buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())],
                        )
                    })
                }
                _ => None,
            };
            if let Some(text) = text
                && !text.trim().is_empty()
            {
                out.push((key, text))
            }
        }
        drop(props);
        CoUninitialize();
        serde_json::to_vec(&out).ok()
    }
}
fn signer(path: &[u16]) -> Option<String> {
    let mut store = HCERTSTORE::default();
    let mut msg = std::ptr::null_mut();
    let mut encoding = CERT_QUERY_ENCODING_TYPE::default();
    // 仅查询嵌入式签名的证书名称, 不执行程序或联网检查信任链. 句柄由本次调用拥有
    unsafe {
        CryptQueryObject(
            CERT_QUERY_OBJECT_FILE,
            path.as_ptr().cast(),
            CERT_QUERY_CONTENT_FLAG_PKCS7_SIGNED_EMBED,
            CERT_QUERY_FORMAT_FLAG_BINARY,
            0,
            Some(&mut encoding),
            None,
            None,
            Some(&mut store),
            Some(&mut msg),
            None,
        )
        .ok()?;
        let result = (|| {
            let mut n = 0;
            CryptMsgGetParam(msg, CMSG_SIGNER_CERT_INFO_PARAM, 0, None, &mut n).ok()?;
            if n as usize > 1024 * 1024 || (n as usize) < size_of::<CERT_INFO>() {
                return None;
            }
            // 缓冲区按指针宽度对齐, 证书匹配期间保持存活
            let mut bytes = vec![0usize; (n as usize).div_ceil(size_of::<usize>())];
            CryptMsgGetParam(
                msg,
                CMSG_SIGNER_CERT_INFO_PARAM,
                0,
                Some(bytes.as_mut_ptr().cast()),
                &mut n,
            )
            .ok()?;
            let cert = CertFindCertificateInStore(
                store,
                encoding,
                0,
                CERT_FIND_SUBJECT_CERT,
                Some(bytes.as_ptr().cast()),
                None,
            );
            if cert.is_null() {
                return None;
            }
            let mut name = [0u16; 512];
            let len = CertGetNameStringW(
                cert,
                CERT_NAME_SIMPLE_DISPLAY_TYPE,
                0,
                None,
                Some(&mut name),
            ) as usize;
            let _ = CertFreeCertificateContext(Some(cert));
            (len > 1 && len <= name.len()).then(|| String::from_utf16_lossy(&name[..len - 1]))
        })();
        let _ = CryptMsgClose(Some(msg));
        let _ = CertCloseStore(Some(store), 0);
        result
    }
}

#[test]
fn selectable_windows_property_names_resolve() {
    for &(_, _, _, name) in xfm_core::FIELDS {
        if name.is_empty() {
            continue;
        }
        let wide: Vec<_> = name.encode_utf16().chain([0]).collect();
        let mut key = PROPERTYKEY::default();
        // 名称缓冲区包含终止符, 输出指针仅在调用期间借用
        let result = unsafe { PSGetPropertyKeyFromName(PCWSTR(wide.as_ptr()), &mut key) };
        assert!(result.is_ok(), "{name}: {result:?}");
    }
}
