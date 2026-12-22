use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use super::BlitzDocument;
use super::tests_mirror::test_identity;

const STYLE: &str = "@font-face { font-family: F; src: url(/f.woff2) format('woff2'); } \
                     p { font-family: F }";

/// Answers one request and returns its path, metadata and `Accept`.
fn answer(mut stream: TcpStream) -> (String, String, String) {
    let lines: Vec<String> = BufReader::new(&stream)
        .lines()
        .map_while(Result::ok)
        .take_while(|line| !line.is_empty())
        .collect();
    let path = lines[0].split(' ').nth(1).unwrap_or_default().to_string();
    let (kind, body) = match path.as_str() {
        "/a.css" => ("text/css", STYLE),
        _ => ("text/plain", ""),
    };
    let _ = write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let header = |name: &str| {
        lines
            .iter()
            .filter_map(|line| line.split_once(": "))
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map_or("-", |(_, value)| value)
            .to_string()
    };
    let metadata = [
        "sec-fetch-dest",
        "sec-fetch-mode",
        "sec-fetch-site",
        "referer",
        "origin",
    ]
    .map(header)
    .join(" ");
    (path, metadata, header("accept"))
}

fn serve() -> (String, Receiver<(String, String, String)>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let origin = format!("http://{}", listener.local_addr().expect("address"));
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().map_while(Result::ok) {
            if tx.send(answer(stream)).is_err() {
                return;
            }
        }
    });
    (origin, rx)
}

/// Scripts, styles, images and fonts reach a server with their page's
/// address and their own purpose, whoever in the engine loads them.
#[test]
fn renderer_requests_say_what_they_are_for() {
    let (origin, requests) = serve();
    let page = format!("{origin}/page");
    let html = "<html><head><link rel='stylesheet' href='/a.css'></head><body><p>text</p>\
                <img src='/i.png'><div style='background-image: url(/b.png); height: 9px'></div>\
                </body></html>";
    let dom = crate::html::Parser::new(html).parse_document();
    let mut document = BlitzDocument::try_from_dom(&dom, Some(&page), &test_identity(), 800, 600)
        .expect("Blitz document should build");
    let _script = document.load_script("/s.js");
    let mut seen = BTreeMap::new();
    let start = Instant::now();
    while seen.len() < 5 && start.elapsed() < Duration::from_secs(10) {
        document.perform_layout();
        while let Ok((path, metadata, accept)) = requests.recv_timeout(Duration::from_millis(20)) {
            seen.insert(path, (metadata, accept));
        }
    }
    let image = "image/png,image/svg+xml,image/*;q=0.8,*/*;q=0.5";
    for (path, purpose, accept) in [
        ("/a.css", "style no-cors", "text/css,*/*;q=0.1"),
        ("/b.png", "image no-cors", image),
        ("/f.woff2", "font cors", "*/*"),
        ("/i.png", "image no-cors", image),
        ("/s.js", "script no-cors", "*/*"),
    ] {
        let expected = (
            format!("{purpose} same-origin {page} -"),
            accept.to_string(),
        );
        assert_eq!(seen.get(path), Some(&expected), "{path} of {seen:?}");
    }
}
