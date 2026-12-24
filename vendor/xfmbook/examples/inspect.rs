use xfmbook::{Epub, package::Package};
fn load(path: &str) -> Option<Epub> {
    Epub::from_source(Package::open(path, Default::default()).ok()?).ok()
}
fn inspect(path: &str) -> Option<String> {
    let book = load(path)?;
    let mut errors = 0;
    book.visit_chapters(0, |i, result| {
        if let Err(e) = result {
            errors += 1;
            eprintln!("chapter={} issue={:?}", i + 1, e.issue);
        }
        true
    });
    let n = book.spine().len();
    let links = book.toc().contents().map_or(0, |root| {
        root.flatten().filter(|item| item.href().is_some()).count()
    });
    let mut read = 0;
    let mut total = 0u64;
    for i in 0..n {
        if let Some(entry) = book.spine().get(i)?.manifest_entry()
            && let Ok(data) = entry.read_bytes()
        {
            read += 1;
            total += data.len() as u64;
        }
    }
    Some(format!(
        "spine={n}, links={links}, text_issues={errors}, readable={read}, bytes={total}"
    ))
}
fn main() -> std::process::ExitCode {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("Usage: inspect BOOK.epub");
        return std::process::ExitCode::FAILURE;
    };
    match inspect(&path) {
        Some(stats) => {
            println!("{stats}");
            std::process::ExitCode::SUCCESS
        }
        None => {
            eprintln!("Index unavailable");
            std::process::ExitCode::FAILURE
        }
    }
}
