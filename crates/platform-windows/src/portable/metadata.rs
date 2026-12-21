//! 单次 GetValues 读取列所需属性. 可选值缺失时保留 None, 不推测大小和时间
use super::*;
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::{
    Devices::PortableDevices::*,
    Foundation::{FILETIME, PROPERTYKEY},
    System::{Com::StructuredStorage::PropVariantToFileTime, Variant::PSTF_UTC},
};
use xfm_platform::PortableEntry;

pub(super) fn keys() -> io::Result<IPortableDeviceKeyCollection> {
    // 在已初始化的 STA 内创建并持有至本次请求结束. Add 复制的是常量属性键
    unsafe {
        let keys: IPortableDeviceKeyCollection =
            CoCreateInstance(&PortableDeviceKeyCollection, None, CLSCTX_INPROC_SERVER)?;
        for key in [
            WPD_OBJECT_PERSISTENT_UNIQUE_ID,
            WPD_OBJECT_CONTENT_TYPE,
            WPD_OBJECT_PARENT_ID,
            WPD_OBJECT_ORIGINAL_FILE_NAME,
            WPD_OBJECT_NAME,
            WPD_OBJECT_SIZE,
            WPD_OBJECT_DATE_MODIFIED,
            WPD_FUNCTIONAL_OBJECT_CATEGORY,
            WPD_STORAGE_DESCRIPTION,
            WPD_STORAGE_CAPACITY,
            WPD_STORAGE_FREE_SPACE_IN_BYTES,
        ] {
            keys.Add(&key)?;
        }
        Ok(keys)
    }
}

pub(super) fn text(values: &IPortableDeviceValues, key: &PROPERTYKEY) -> Option<String> {
    // GetStringValue 返回独立的 COM 分配字符串, 解码失败时也释放
    unsafe {
        let ptr = values.GetStringValue(key).ok()?;
        if ptr.is_null() {
            return None;
        }
        let value = ptr.to_string().ok();
        CoTaskMemFree(Some(ptr.0.cast()));
        value.filter(|s| object::valid(s))
    }
}

fn size(values: &IPortableDeviceValues, key: &PROPERTYKEY) -> Option<u64> {
    // 返回按值复制的无符号数. 驱动的未知容量标记不能当作可用空间
    unsafe { values.GetUnsignedLargeIntegerValue(key) }
        .ok()
        .filter(|n| *n != u64::MAX)
}

fn time(value: FILETIME) -> Option<SystemTime> {
    let ticks = (u64::from(value.dwHighDateTime) << 32) | u64::from(value.dwLowDateTime);
    let delta = ticks.checked_sub(116_444_736_000_000_000)?;
    UNIX_EPOCH.checked_add(Duration::new(
        delta / 10_000_000,
        (delta % 10_000_000) as u32 * 100,
    ))
}

pub(super) fn persistent(values: &IPortableDeviceValues) -> Option<String> {
    text(values, &WPD_OBJECT_PERSISTENT_UNIQUE_ID)
}

pub(super) fn unavailable(object: &str) -> PortableEntry {
    PortableEntry {
        id: format!("!{object}"),
        name: xfm_core::tr("未命名项目").to_owned(),
        available: false,
        folder: false,
        bytes: None,
        modified: None,
        capacity: None,
        free: None,
    }
}

pub(super) fn entry(
    device: &str,
    parent: Option<route::Parent<'_>>,
    object: &str,
    values: &IPortableDeviceValues,
) -> io::Result<Option<PortableEntry>> {
    // 所有属性只在本次 STA 的 COM 容器存活时读取, 不把接口传到 UI
    let kind = unsafe { values.GetGuidValue(&WPD_OBJECT_CONTENT_TYPE) }.ok();
    let storage = unsafe { values.GetGuidValue(&WPD_FUNCTIONAL_OBJECT_CATEGORY) }.ok()
        == Some(WPD_FUNCTIONAL_CATEGORY_STORAGE);
    // 根目录有时还列出相机功能,联系人和其他非存储服务
    if kind == Some(WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT) && !storage {
        return Ok(None);
    }
    let actual_parent = text(values, &WPD_OBJECT_PARENT_ID);
    if let (Some(expected), Some(actual)) = (parent, actual_parent.as_ref())
        && actual != expected.raw
    {
        return Err(io::ErrorKind::NotFound.into());
    }
    let folder = storage || kind == Some(WPD_CONTENT_TYPE_FOLDER);
    let name = text(values, &WPD_OBJECT_ORIGINAL_FILE_NAME)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| text(values, &WPD_OBJECT_NAME))
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            storage
                .then(|| text(values, &WPD_STORAGE_DESCRIPTION))
                .flatten()
        })
        .filter(|s| !s.trim().is_empty());
    // PropVariantToFileTime 支持多种日期表达. 属性容器返回的 PROPVARIANT 由 windows-rs 清理
    let modified = unsafe {
        values
            .GetValue(&WPD_OBJECT_DATE_MODIFIED)
            .ok()
            .and_then(|v| PropVariantToFileTime(&v, PSTF_UTC).ok())
    }
    .and_then(time);
    let capacity = storage
        .then(|| size(values, &WPD_STORAGE_CAPACITY))
        .flatten();
    let free = storage
        .then(|| size(values, &WPD_STORAGE_FREE_SPACE_IN_BYTES))
        .flatten()
        .filter(|f| capacity.is_none_or(|c| *f <= c));
    let token = persistent(values)
        .filter(|_| folder || (kind.is_some() && name.is_some()))
        .map(|puid| object::encode(device, object, &puid))
        .or_else(|| {
            let parent = parent?;
            if !folder || actual_parent.as_deref() != Some(parent.raw) {
                return None;
            }
            route::bind(device, parent, object, name.as_deref()?, storage, capacity)
        });
    let available = token.is_some();
    Ok(Some(PortableEntry {
        id: token.unwrap_or_else(|| format!("!{object}")),
        name: name.unwrap_or_else(|| {
            if storage {
                xfm_core::tr("未命名存储")
            } else {
                xfm_core::tr("未命名项目")
            }
            .to_owned()
        }),
        available,
        folder,
        bytes: if folder {
            None
        } else {
            size(values, &WPD_OBJECT_SIZE)
        },
        modified,
        capacity,
        free,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parent(raw: &str) -> route::Parent<'_> {
        route::Parent {
            raw,
            token: "",
            arrival: Some(1),
        }
    }

    #[test]
    fn storage_folder_and_file_properties_use_real_wpd_containers_without_a_device() {
        sta(|| {
            let _keys = keys()?;
            // 只使用系统内存容器构造样本, 不枚举或连接设备
            unsafe {
                let values: IPortableDeviceValues =
                    CoCreateInstance(&PortableDeviceValues, None, CLSCTX_INPROC_SERVER)?;
                values.SetGuidValue(
                    &WPD_OBJECT_CONTENT_TYPE,
                    &WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT,
                )?;
                values.SetGuidValue(
                    &WPD_FUNCTIONAL_OBJECT_CATEGORY,
                    &WPD_FUNCTIONAL_CATEGORY_DEVICE,
                )?;
                assert!(entry("A", None, "x", &values)?.is_none());
                values.SetGuidValue(
                    &WPD_FUNCTIONAL_OBJECT_CATEGORY,
                    &WPD_FUNCTIONAL_CATEGORY_STORAGE,
                )?;
                values.SetStringValue(&WPD_STORAGE_DESCRIPTION, w!("内部共享存储空间"))?;
                values.SetStringValue(&WPD_OBJECT_PERSISTENT_UNIQUE_ID, w!("storage"))?;
                values.SetStringValue(&WPD_OBJECT_PARENT_ID, w!("DEVICE"))?;
                values.SetUnsignedLargeIntegerValue(&WPD_STORAGE_CAPACITY, 449 << 30)?;
                values.SetUnsignedLargeIntegerValue(&WPD_STORAGE_FREE_SPACE_IN_BYTES, 39 << 30)?;
                let item = entry("A", Some(parent("DEVICE")), "s1", &values)?.unwrap();
                assert_eq!(item.name, "内部共享存储空间");
                assert_eq!(
                    (item.folder, item.bytes, item.capacity, item.free),
                    (true, None, Some(449 << 30), Some(39 << 30))
                );
                assert_eq!(object::decode("A", &item.id), Some(("s1", "storage")));
                assert_eq!(
                    entry("A", Some(parent("s2")), "s1", &values)
                        .unwrap_err()
                        .kind(),
                    io::ErrorKind::NotFound
                );
                values.SetUnsignedLargeIntegerValue(&WPD_STORAGE_FREE_SPACE_IN_BYTES, 450 << 30)?;
                assert_eq!(entry("A", None, "s1", &values)?.unwrap().free, None);

                let values: IPortableDeviceValues =
                    CoCreateInstance(&PortableDeviceValues, None, CLSCTX_INPROC_SERVER)?;
                values.SetGuidValue(&WPD_OBJECT_CONTENT_TYPE, &WPD_CONTENT_TYPE_FOLDER)?;
                values.SetStringValue(&WPD_OBJECT_NAME, w!("DCIM"))?;
                assert!(!entry("A", None, "dcim", &values)?.unwrap().available);
                values.SetStringValue(&WPD_OBJECT_PARENT_ID, w!("s1"))?;
                let mut row = entry("A", Some(parent("s1")), "dcim", &values)?.unwrap();
                assert!(row.available && route::fallback(&row.id));
                let mut duplicate = [row.clone(), row.clone()];
                route::disambiguate(&mut duplicate);
                assert!(duplicate.iter().all(|item| !item.available));
                row = entry(
                    "A",
                    Some(route::Parent {
                        arrival: None,
                        ..parent("s1")
                    }),
                    "dcim",
                    &values,
                )?
                .unwrap();
                assert!(!row.available);
                values.SetGuidValue(&WPD_OBJECT_CONTENT_TYPE, &WPD_CONTENT_TYPE_GENERIC_FILE)?;
                assert!(
                    !entry("A", Some(parent("s1")), "f", &values)?
                        .unwrap()
                        .available
                );
                values.SetGuidValue(&WPD_OBJECT_CONTENT_TYPE, &WPD_CONTENT_TYPE_FOLDER)?;
                values.SetStringValue(&WPD_OBJECT_PERSISTENT_UNIQUE_ID, w!("id"))?;
                let folder = entry("A", None, "dcim", &values)?.unwrap();
                assert!(folder.folder);
                assert_eq!(folder.name, "DCIM");
                assert_eq!(
                    (folder.bytes, folder.free, folder.modified),
                    (None, None, None)
                );
                values.SetGuidValue(&WPD_OBJECT_CONTENT_TYPE, &WPD_CONTENT_TYPE_GENERIC_FILE)?;
                values.SetStringValue(&WPD_OBJECT_PARENT_ID, w!("dcim"))?;
                values.SetStringValue(&WPD_OBJECT_ORIGINAL_FILE_NAME, w!("实际文件名.jpg"))?;
                values.SetUnsignedLargeIntegerValue(&WPD_OBJECT_SIZE, 1 << 42)?;
                let file = entry("A", Some(parent("dcim")), "file1", &values)?.unwrap();
                assert!(!file.folder);
                assert_eq!(file.name, "实际文件名.jpg");
                assert_eq!(file.bytes, Some(1 << 42));
            }
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn timestamps_preserve_subsecond_precision_and_skip_unknown_values() {
        let ticks = 116_444_736_000_000_000u64 + 1_234_567;
        let sample = FILETIME {
            dwHighDateTime: (ticks >> 32) as u32,
            dwLowDateTime: ticks as u32,
        };
        assert_eq!(
            time(sample),
            Some(UNIX_EPOCH + Duration::from_nanos(123_456_700))
        );
        assert_eq!(time(FILETIME::default()), None);
    }
}
