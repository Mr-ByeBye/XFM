//! 仅在定向查询中读取当前系统登记的文件菜单. 系统索引只用于寻找候选,
//! 必须同时验证本地包清单, 当前用户的 PackagedCom 注册及菜单自身的标题
use super::{
    discovery::{Selection, alias},
    *,
};
use resvg::usvg::roxmltree::{Document, Node, ParsingOptions};
use std::io::Read;

const INDEX: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\AppModel\StateRepository\Cache";
const CATEGORY: &str = "windows.fileExplorerContextMenus";
const MAX_BYTES: u64 = 1024 * 1024;

fn desktop(node: Node<'_, '_>, name: &str) -> bool {
    node.tag_name().name() == name
        && matches!(
            node.tag_name().namespace(),
            Some(
                "http://schemas.microsoft.com/appx/manifest/desktop/windows10/4"
                    | "http://schemas.microsoft.com/appx/manifest/desktop/windows10/5"
            )
        )
}

// 只接受当前应用下 FileExplorerContextMenus 的直接子项, 不把打开方式或其他 COM 类当作菜单
fn manifest(xml: &str, package: &str, app: &str, selection: &Selection) -> Option<GUID> {
    let doc = Document::parse_with_options(
        xml,
        ParsingOptions {
            nodes_limit: 16_384,
            ..Default::default()
        },
    )
    .ok()?;
    let root = doc.root_element();
    let identity = root.children().find(|node| node.has_tag_name("Identity"))?;
    if identity.attribute("Name")? != package.split_once('_')?.0 {
        return None;
    }
    let applications = root
        .children()
        .find(|node| node.has_tag_name("Applications"))?;
    let application = applications
        .children()
        .find(|node| node.has_tag_name("Application") && node.attribute("Id") == Some(app))?;
    let extensions = application
        .children()
        .find(|node| node.has_tag_name("Extensions"))?;
    let mut found = None;
    for ext in extensions
        .children()
        .filter(|node| desktop(*node, "Extension") && node.attribute("Category") == Some(CATEGORY))
    {
        for entry in ext
            .children()
            .filter(|node| desktop(*node, "FileExplorerContextMenus"))
        {
            for kind in entry.children().filter(|node| desktop(*node, "ItemType")) {
                if !selection.accepts(kind.attribute("Type")?) {
                    continue;
                }
                for verb in kind.children().filter(|node| desktop(*node, "Verb")) {
                    let class = filter::id(verb.attribute("Clsid")?)?;
                    if found.replace(class).is_some_and(|old| old != class) {
                        return None;
                    }
                }
            }
        }
    }
    found.map(GUID::from_u128)
}

fn class_registration(package: &str, app: &str, class: GUID, blocked: &[String]) -> bool {
    let name = format!("{{{class:?}}}");
    if blocked
        .iter()
        .any(|s| filter::id(s) == Some(class.to_u128()))
        || !policy_allows(&name)
        || !missing(CLASSES_ROOT.open(format!(r"CLSID\{name}")))
    {
        return false;
    }
    let Ok(index) = CLASSES_ROOT.open(format!(r"PackagedCom\ClassIndex\{name}")) else {
        return false;
    };
    let Ok(mut packages) = index.keys() else {
        return false;
    };
    if packages.next().as_deref() != Some(package) || packages.next().is_some() {
        return false;
    }
    let Ok(reg) = CLASSES_ROOT.open(format!(r"PackagedCom\Package\{package}")) else {
        return false;
    };
    let Ok(key) = reg.open(format!(r"Class\{name}")) else {
        return false;
    };
    let Ok(server) = key.get_u32("ServerId") else {
        return false;
    };
    // 不启动注册表中指定的独立 EXE, 只允许由系统代理承载该应用已登记的类
    key.get_string("DllPath").is_ok_and(|path| !path.is_empty())
        && reg.open(format!(r"Server\{server}")).is_ok_and(|s| {
            s.get_string("ApplicationId").is_ok_and(|id| id == app)
                && s.get_string("SurrogateAppId")
                    .is_ok_and(|id| filter::id(&id).is_some())
        })
}

struct Package {
    name: String,
    app: String,
    directory: PathBuf,
    executable: Option<String>,
}

fn candidate(index: &Key, entry: &str, label: &str) -> Option<Package> {
    if entry.is_empty() || !entry.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let ext = index
        .open(format!(r"ApplicationExtension\Data\{entry}"))
        .ok()?;
    if ext.get_string("Category").ok()? != CATEGORY {
        return None;
    }
    let app = index
        .open(format!(
            r"Application\Data\{:x}",
            ext.get_u32("Application").ok()?
        ))
        .ok()?;
    let pkg = index
        .open(format!(r"Package\Data\{:x}", app.get_u32("Package").ok()?))
        .ok()?;
    let name = pkg.get_string("PackageFullName").ok()?;
    if name.len() > 256
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
    {
        return None;
    }
    let id = app.get_string("PackageRelativeApplicationId").ok()?;
    let executable = app.get_string("Executable").ok();
    let matches = |s: &str| alias(s, label);
    if !(matches(name.split_once('_')?.0)
        || matches(&id)
        || app.get_string("DisplayName").is_ok_and(|s| matches(&s))
        || pkg.get_string("DisplayName").is_ok_and(|s| matches(&s))
        || executable
            .as_deref()
            .and_then(|s| Path::new(s).file_stem())
            .and_then(|s| s.to_str())
            .is_some_and(matches))
    {
        return None;
    }
    let directory = PathBuf::from(pkg.get_string("InstalledLocation").ok()?);
    if directory.file_name()?.to_str()? != name {
        return None;
    }
    Some(Package {
        name,
        app: id,
        directory,
        executable,
    })
}

fn find(label: &str, selection: &Selection, blocked: &[String]) -> Option<(GUID, Package)> {
    // Windows 的索引布局可能变化. 缺项, 迁移中或无权限时均让正常 Shell 查询接管
    let index = LOCAL_MACHINE.open(INDEX).ok()?;
    let entries = index
        .open(format!(r"ApplicationExtension\Index\Category\{CATEGORY}"))
        .ok()?;
    let mut found = None;
    for (i, entry) in entries.keys().ok()?.enumerate() {
        if i >= 64 {
            return None;
        }
        let Some(pkg) = candidate(&index, &entry, label) else {
            continue;
        };
        let path = pkg.directory.join("AppxManifest.xml");
        if !crate::menu_apps::discovery::local_file(&path) {
            return None;
        }
        let mut xml = String::new();
        let mut file = std::fs::File::open(&path).ok()?.take(MAX_BYTES + 1);
        if file.read_to_string(&mut xml).ok()? as u64 > MAX_BYTES {
            return None;
        }
        let class = manifest(&xml, &pkg.name, &pkg.app, selection)?;
        if !class_registration(&pkg.name, &pkg.app, class, blocked) || found.is_some() {
            return None;
        }
        found = Some((class, pkg));
    }
    found
}

pub(super) fn resolve(label: &str, selection: &Selection, blocked: &[String]) -> Option<GUID> {
    find(label, selection, blocked).map(|(id, _)| id)
}

pub(super) fn icon(label: &str) -> Option<PathBuf> {
    if !xfm_platform::registered_menu_name(label) {
        return None;
    }
    let (_, pkg) = find(label, &Selection::Files(None), &[])
        .or_else(|| find(label, &Selection::Folders, &[]))?;
    let exe = Path::new(pkg.executable.as_deref()?);
    if !exe
        .components()
        .all(|p| matches!(p,std::path::Component::Normal(s) if !s.encode_wide().any(|ch|ch==58)))
    {
        return None;
    }
    let path = pkg.directory.join(exe);
    crate::menu_apps::discovery::candidate(&path).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    const ID: &str = "11223344-5566-7788-9900-aabbccddeeff";
    const OTHER: &str = "11223344-5566-7788-9900-aabbccddee00";
    fn xml(extra: &str) -> String {
        format!(
            r#"<Package xmlns:d="http://schemas.microsoft.com/appx/manifest/desktop/windows10/4" xmlns:x="http://schemas.microsoft.com/appx/manifest/desktop/windows10/5">
        <Identity Name="Sample"/>
        <Applications><Application Id="App"><Extensions>
        <d:Extension Category="windows.fileExplorerContextMenus"><d:FileExplorerContextMenus>
        <x:ItemType Type=".zip"><x:Verb Id="Files" Clsid="{ID}"/></x:ItemType>
        <x:ItemType Type="Directory"><x:Verb Id="Dirs" Clsid="{OTHER}"/></x:ItemType>
        {extra}
        </d:FileExplorerContextMenus></d:Extension>
        </Extensions></Application></Applications></Package>"#
        )
    }
    #[test]
    fn package_must_declare_this_app_and_selection() {
        let files = Selection::Files(Some(".ZIP".into()));
        let doc = xml("");
        let read = |doc: &str, kind: &Selection| {
            manifest(doc, "Sample_1", "App", kind).map(|v| v.to_u128())
        };
        assert_eq!(read(&doc, &files), filter::id(ID));
        assert_eq!(read(&doc, &Selection::Folders), filter::id(OTHER));
        assert_eq!(read(&doc, &Selection::Files(None)), None);
        assert_eq!(manifest(&doc, "Other_1", "App", &files), None);
        assert_eq!(manifest(&doc, "Sample_1", "Other", &files), None);
        assert_eq!(
            read(
                &doc.replace(CATEGORY, "windows.fileTypeAssociation"),
                &files
            ),
            None
        );
        assert_eq!(
            read(&doc.replace("desktop/windows10/5", "other"), &files),
            None
        );
        let extra = |id: &str| {
            xml(&format!(
                r#"<x:ItemType Type="*"><x:Verb Id="All" Clsid="{id}"/></x:ItemType>"#
            ))
        };
        assert_eq!(read(&extra(OTHER), &files), None);
        assert_eq!(read(&extra(ID), &files), filter::id(ID));
    }
}
