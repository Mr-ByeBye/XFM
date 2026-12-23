use std::{collections::BTreeMap, env, error::Error, fs, path::PathBuf};

type Dictionary = BTreeMap<String, String>;

fn read(code: &str) -> Result<Dictionary, Box<dyn Error>> {
    let path = format!("../../locales/{code}.json");
    println!("cargo:rerun-if-changed={path}");
    let data = fs::read(&path)?;
    Ok(serde_json::from_slice(&data).map_err(|e| format!("{path}: {e}"))?)
}

fn main() -> Result<(), Box<dyn Error>> {
    let source = read("zh-CN")?;
    let translated = [
        ("zh-TW", read("zh-TW")?),
        ("en-US", read("en-US")?),
        ("ja-JP", read("ja-JP")?),
    ];
    for (code, table) in &translated {
        if table.len() != source.len() {
            return Err(format!("{code}: language key count differs from zh-CN").into());
        }
    }

    // 共享中文键, 按固定顺序写入 UTF-8 文本. NUL 分隔允许译文包含换行或制表符.
    let mut data = String::new();
    for key in source.keys() {
        if key.contains('\0') {
            return Err("NUL in language key".into());
        }
        data.push_str(key);
        data.push('\0');
        for (code, table) in &translated {
            let text = table
                .get(key)
                .ok_or_else(|| format!("{code}: missing {key}"))?;
            if text.contains('\0') {
                return Err(format!("{code}: NUL in translation for {key}").into());
            }
            data.push_str(text);
            data.push('\0');
        }
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").ok_or("missing OUT_DIR")?);
    fs::write(out.join("translations.bin"), data)?;
    println!("cargo:rustc-env=XFM_TRANSLATION_COUNT={}", source.len());
    Ok(())
}
