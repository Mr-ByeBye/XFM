//! XFM 用匿名管道传输选择参数和结果, 不把路径放在命令行
use super::*;
use std::{io, sync::OnceLock};
type Transport = fn(&[u8]) -> io::Result<Vec<u8>>;
static TRANSPORT: OnceLock<Transport> = OnceLock::new();

/// Install the application's isolated Windows dialog transport.
pub fn install_picker(send: Transport) {
    let _ = TRANSPORT.set(send);
}

#[derive(serde::Serialize, serde::Deserialize)]
enum Request {
    Open {
        files: bool,
        dirs: bool,
        multiple: bool,
        prompt: Option<String>,
    },
    Save(PathBuf, Option<String>),
}
impl Request {
    fn show(self) -> Result<Option<Vec<PathBuf>>> {
        match self {
            Self::Open {
                files,
                dirs,
                multiple,
                prompt,
            } => file_open_dialog(
                PathPromptOptions {
                    files,
                    directories: dirs,
                    multiple,
                    prompt: prompt.map(Into::into),
                },
                None,
            ),
            Self::Save(dir, name) => Ok(file_save_dialog(dir, name, None)?.map(|p| vec![p])),
        }
    }
    fn execute(self) -> Result<Option<Vec<PathBuf>>> {
        if let Some(send) = TRANSPORT.get() {
            let bytes = send(&serde_json::to_vec(&self)?)?;
            Ok(serde_json::from_slice(&bytes)?)
        } else {
            // Independent GPUI users without the XFM process host
            unsafe {
                OleInitialize(None)?;
            }
            let result = self.show();
            unsafe {
                OleUninitialize();
            }
            result
        }
    }
}
/// Run on an initialized STA in the dedicated picker process.
pub fn run_picker(bytes: &[u8]) -> io::Result<Vec<u8>> {
    let req: Request = serde_json::from_slice(bytes)?;
    Ok(serde_json::to_vec(&req.show().map_err(io::Error::other)?)?)
}
pub(super) fn open(options: PathPromptOptions, tx: oneshot::Sender<Result<Option<Vec<PathBuf>>>>) {
    let req = Request::Open {
        files: options.files,
        dirs: options.directories,
        multiple: options.multiple,
        prompt: options.prompt.map(|p| p.to_string()),
    };
    let _ = std::thread::Builder::new()
        .name("xfm-open-picker".into())
        .spawn(move || {
            let _ = tx.send(req.execute());
        });
}
pub(super) fn save(
    dir: PathBuf,
    name: Option<String>,
    tx: oneshot::Sender<Result<Option<PathBuf>>>,
) {
    let _ = std::thread::Builder::new()
        .name("xfm-save-picker".into())
        .spawn(move || {
            let _ = tx.send(
                Request::Save(dir, name)
                    .execute()
                    .map(|v| v.and_then(|mut paths| paths.pop())),
            );
        });
}
