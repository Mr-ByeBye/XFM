use xfm_core::NameFilter;

#[test]
fn matches_chinese_and_unicode_case_folding() {
    assert!(NameFilter::new("中文").matches("我有中文.txt".as_ref()));
    assert!(NameFilter::new("STRASSE").matches("Straße.pdf".as_ref()));
    assert!(NameFilter::new("Σ").matches("ος.txt".as_ref()));
    assert!(NameFilter::new("").matches("anything".as_ref()));
    assert!(!NameFilter::new("中文").matches("文中.txt".as_ref()));
}
