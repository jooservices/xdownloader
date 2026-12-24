use xd_feature_library::domain::filter::fold;

// AC1
#[test]
fn ac1_accentless_search_finds_vietnamese_name() {
    let name = fold("Bài giảng Giải tích 1.mp4");
    let query = fold("bai giang");
    assert!(name.contains(&query));
}
