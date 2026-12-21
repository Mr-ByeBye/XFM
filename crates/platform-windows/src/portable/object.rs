//! 不向文件系统暴露虚拟路径. 设备对象 ID 在跨 WPD 会话时可能变化, 必须重查持久 ID.
use super::*;
use std::hash::{DefaultHasher, Hash, Hasher};
use windows::{
    Win32::{
        Devices::PortableDevices::{
            IPortableDeviceContent, IPortableDevicePropVariantCollection, IPortableDeviceValues,
            PortableDevicePropVariantCollection, PortableDeviceValues,
            WPD_OBJECT_PERSISTENT_UNIQUE_ID,
        },
        System::{Com::StructuredStorage::PROPVARIANT, Variant::VT_LPWSTR},
    },
    core::HSTRING,
};

pub(super) fn valid(text: &str) -> bool {
    !text.is_empty() && text.len() <= 4096 && !text.contains('\0')
}

pub(super) fn scope(device: &str) -> u64 {
    let mut state = DefaultHasher::new();
    device.hash(&mut state);
    state.finish()
}

// 短摘要只隔离不同设备的 UI 选择, 不作为授权凭据. 真正访问前必须核对精确设备与对象持久 ID
pub(super) fn encode(device: &str, object: &str, persistent: &str) -> String {
    format!(
        "{:016x}:{}:{object}{persistent}",
        scope(device),
        object.len()
    )
}

pub(super) fn decode<'a>(device: &str, token: &'a str) -> Option<(&'a str, &'a str)> {
    if token.len() > 8256 {
        return None;
    }
    let (source, rest) = token.split_once(':')?;
    if u64::from_str_radix(source, 16).ok()? != scope(device) {
        return None;
    }
    let (length, value) = rest.split_once(':')?;
    let (object, persistent) = value.split_at_checked(length.parse().ok()?)?;
    (valid(object) && object != "DEVICE" && valid(persistent)).then_some((object, persistent))
}

pub(super) fn translate(content: &IPortableDeviceContent, persistent: &str) -> io::Result<String> {
    let keys = single(persistent)?;
    // 输入集合和 WPD 会话均由本次请求的 STA 持有. 只取出一个字符串, 不向外转移接口
    let ids = unsafe { content.GetObjectIDsFromPersistentUniqueIDs(&keys)? };
    first(&ids)
}

pub(super) fn single(persistent: &str) -> io::Result<IPortableDevicePropVariantCollection> {
    // WPD 要求 VT_LPWSTR, 不能使用默认生成 VT_BSTR 的 From<&str>.
    // 让系统属性容器建立字符串的深拷贝. windows-rs 管理 PROPVARIANT 清理
    unsafe {
        let names: IPortableDeviceValues =
            CoCreateInstance(&PortableDeviceValues, None, CLSCTX_INPROC_SERVER)?;
        names.SetStringValue(&WPD_OBJECT_PERSISTENT_UNIQUE_ID, &HSTRING::from(persistent))?;
        let key = names.GetValue(&WPD_OBJECT_PERSISTENT_UNIQUE_ID)?;
        let list: IPortableDevicePropVariantCollection = CoCreateInstance(
            &PortableDevicePropVariantCollection,
            None,
            CLSCTX_INPROC_SERVER,
        )?;
        list.Add(&key)?;
        Ok(list)
    }
}

fn first(out: &IPortableDevicePropVariantCollection) -> io::Result<String> {
    // 让 GetAt 填充零初始化的输出结构, 复制值由其 Drop 自动释放
    unsafe {
        let mut value = PROPVARIANT::default();
        out.GetAt(0, &raw mut value)?;
        // 只有在类型匹配时访问联合体中的字符串, 在 value 释放前完成复制
        if value.Anonymous.Anonymous.vt == VT_LPWSTR {
            let ptr = value.Anonymous.Anonymous.Anonymous.pwszVal;
            if !ptr.is_null()
                && let Ok(name) = ptr.to_string()
                && valid(&name)
                && name != "DEVICE"
            {
                return Ok(name);
            }
        }
    }
    Err(io::ErrorKind::NotFound.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn persistent_ids_roundtrip_as_native_wpd_strings_without_a_device() {
        worker::run(Some(Default::default()), Duration::from_secs(5), |_| {
            let puid = "平板:01/2";
            assert_eq!(first(&single(puid)?)?, puid);
            assert_eq!(
                first(&single("")?).unwrap_err().kind(),
                io::ErrorKind::NotFound
            );
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn opaque_id_keeps_unicode_and_delimiters_but_rejects_wrong_device_and_root() {
        let token = encode("A", "内存:23", "P:文件/1");
        assert_eq!(decode("A", &token), Some(("内存:23", "P:文件/1")));
        assert_eq!(decode("B", &token), None);
        for (id, puid) in [("DEVICE", "x"), ("a", ""), ("", "x"), ("a\0b", "x")] {
            assert_eq!(decode("A", &encode("A", id, puid)), None);
        }
        assert!(decode("A", &format!("{:x}:1:平板", scope("A"))).is_none());
        assert!(decode("A", r"C:\dir\test").is_none());
    }
}
