pub(in crate::window) fn chrome_display_url(url: &str) -> String {
    if url.contains("/fixtures/aurora-search/") {
        "https://aurora.sovereign/search".to_string()
    } else if url.contains("/fixtures/google-homepage/") {
        "https://google.com/search".to_string()
    } else if url.contains("/fixtures/demo/") {
        "aurora://fixture/demo".to_string()
    } else {
        url.to_string()
    }
}
