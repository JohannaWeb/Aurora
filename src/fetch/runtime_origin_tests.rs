use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;
use std::time::{Duration, Instant};

use crate::fetch::profile::ProfileContext;
use crate::html::Parser;
use crate::identity::Capabilities;
use crate::js_engine::{EventLoopScheduler, JsRuntime, NavigationHost};
use crate::js_v8::V8Runtime;

fn runtime_with_profile(profile: ProfileContext, url: &str) -> V8Runtime {
    let dom = Parser::new("<html><body></body></html>").parse_document();
    let mut rt = V8Runtime::with_profile(dom, None, Capabilities::all(), profile);
    rt.set_document_url(url);
    rt
}

#[test]
fn script_requests_respect_credentials_in_both_directions() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = server.local_addr().unwrap().port();
    let base = format!("http://127.0.0.1:{port}/probe-{port}/");
    let other = "http://127.0.0.1:1";
    thread::spawn(move || {
        for mut stream in server.incoming().take(7).flatten() {
            let mut reader = std::io::BufReader::new(&mut stream);
            let mut request = String::new();
            while !request.ends_with("\r\n\r\n") {
                if std::io::BufRead::read_line(&mut reader, &mut request).unwrap() == 0 {
                    return;
                }
            }
            let path = request.split_whitespace().nth(1).unwrap();
            let name = path.rsplit('/').next().unwrap();
            let allow = if name == "wild" { "*" } else { other };
            let sent = request.lines().any(|line| {
                line.to_ascii_lowercase().starts_with("cookie:") && line.contains("probe=1")
            });
            let body = if sent { "yes" } else { "no" };
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nAccess-Control-Allow-Origin: {allow}\r\n\
                Access-Control-Allow-Credentials: true\r\nCache-Control: no-store\r\n\
                Set-Cookie: {name}=1; Path=/probe-{port}/\r\nContent-Length: {}\r\n\
                Connection: close\r\n\r\n{body}",
                body.len()
            )
            .unwrap();
        }
    });

    let mut rt = runtime_with_profile(ProfileContext::shared_default(), &base);
    rt.execute("document.cookie='probe=1'").unwrap();
    rt.execute(&format!(
        r#"
        const base = '{base}';
        const calls = [];
        async function send(path, options) {{
            try {{ calls.push(await (await fetch(base + path, options)).text()); }}
            catch {{ calls.push('blocked'); }}
        }}
        function sync(path, include) {{
            const xhr = new XMLHttpRequest();
            xhr.open('GET', base + path, false);
            xhr.withCredentials = include;
            xhr.send();
            calls.push(xhr.responseText);
        }}
        (async () => {{
            await send('local');
            await send('omit', {{credentials: 'omit'}});
        }})();
    "#
    ))
    .unwrap();
    let wait = |rt: &mut V8Runtime, n: &str| {
        let deadline = Instant::now() + Duration::from_secs(3);
        while rt.eval_to_string("calls.length").unwrap() != n {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for {n} responses"
            );
            rt.tick(Instant::now());
            thread::sleep(Duration::from_millis(5));
        }
    };
    wait(&mut rt, "2");
    rt.set_document_url(other);
    rt.execute(
        r#"
        (async () => {
            await send('cross');
            await send('explicit', {credentials: 'include'});
            await send('wild', {credentials: 'include'});
            sync('xhr', false);
            sync('xhrinc', true);
        })();
    "#,
    )
    .unwrap();
    wait(&mut rt, "7");
    assert_eq!(
        rt.eval_to_string("calls.join(',')").unwrap(),
        "yes,no,no,yes,blocked,no,yes"
    );
    rt.set_document_url(&base);
    assert_eq!(
        rt.eval_to_string(
            r#"
        ['local', 'omit', 'cross', 'explicit', 'xhr', 'xhrinc']
            .filter(name => document.cookie.includes(name + '=1')).join()
    "#
        )
        .unwrap(),
        "local,explicit,xhrinc"
    );
}

#[test]
fn v8_runtimes_isolate_cookies_and_local_storage_by_profile_and_share_within_profile() {
    let alice = ProfileContext::new("did:aurora:alice");
    let bob = ProfileContext::new("did:aurora:bob");

    let mut alice_tab_1 = runtime_with_profile(alice.clone(), "https://app.example/page1");
    let mut alice_tab_2 = runtime_with_profile(alice, "https://app.example/page2");
    let mut bob_tab = runtime_with_profile(bob, "https://app.example/page1");

    alice_tab_1
        .execute(
            r#"
            document.cookie = 'sid=alice-secret';
            localStorage.setItem('theme', 'solarized');
            "#,
        )
        .unwrap();

    // Second tab in Alice's profile shares Alice's cookies and localStorage.
    assert_eq!(
        alice_tab_2
            .eval_to_string("document.cookie + '|' + localStorage.getItem('theme')")
            .unwrap(),
        "sid=alice-secret|solarized"
    );

    // Bob's profile sees neither Alice's cookie nor her localStorage.
    assert_eq!(
        bob_tab
            .eval_to_string("document.cookie + '|' + String(localStorage.getItem('theme'))")
            .unwrap(),
        "|null"
    );
}

#[test]
fn js_fetch_enforces_cors_and_filters_cross_origin_response_headers() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        for _ in 0..2 {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut buf = [0u8; 2048];
            let n = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..n]);
            let first_line = req.lines().next().unwrap_or("");
            let response = if first_line.contains("/allowed") {
                "HTTP/1.1 200 OK\r\n\
                     Access-Control-Allow-Origin: http://127.0.0.1:9999\r\n\
                     Access-Control-Expose-Headers: X-Public\r\n\
                     X-Public: visible\r\n\
                     X-Secret: hidden\r\n\
                     Set-Cookie: leaked=1\r\n\
                     Content-Length: 2\r\n\
                     Connection: close\r\n\r\nok"
                    .to_owned()
            } else {
                "HTTP/1.1 200 OK\r\n\
                 Content-Length: 6\r\n\
                 Connection: close\r\n\r\nsecret"
                    .to_string()
            };
            let _ = stream.write_all(response.as_bytes());
        }
    });

    let mut rt = runtime_with_profile(ProfileContext::ephemeral(), "http://127.0.0.1:9999/");
    rt.execute(&format!(
        r#"
        window.__blocked = '';
        window.__allowed = '';
        fetch('http://127.0.0.1:{port}/denied')
            .then(function() {{ window.__blocked = 'unexpected-ok'; }})
            .catch(function(e) {{ window.__blocked = 'err:' + String(e); }});
        fetch('http://127.0.0.1:{port}/allowed')
            .then(function(res) {{
                var pub = res.headers.get('x-public');
                var sec = res.headers.get('x-secret');
                var sc = res.headers.get('set-cookie');
                return res.text().then(function(body) {{
                    window.__allowed = body + '|' + pub + '|' + String(sec) + '|' + String(sc);
                }});
            }})
            .catch(function(e) {{ window.__allowed = 'err:' + String(e); }});
        "#
    ))
    .unwrap();

    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        rt.tick(Instant::now() + Duration::from_millis(20));
        let done = rt
            .eval_to_string("window.__blocked && window.__allowed ? 'yes' : ''")
            .unwrap();
        if done == "yes" {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    let _ = server.join();

    // The server answered both; the page is not told why it gets nothing.
    assert_eq!(
        rt.eval_to_string("window.__blocked").unwrap(),
        "err:TypeError: Failed to fetch"
    );
    assert_eq!(
        rt.eval_to_string("window.__allowed").unwrap(),
        "ok|visible|null|null"
    );
}

/// Script sees the response types the Fetch standard gives it, and a
/// redirect to another origin does not get around CORS.
#[test]
fn responses_are_filtered_by_mode_redirects_and_origin() {
    let serve = |respond: fn(&str, u16) -> String, other: u16| {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let port = listener.local_addr().expect("address").port();
        thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut buf = [0u8; 2048];
                let n = stream.read(&mut buf).unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                let path = request.split(' ').nth(1).unwrap_or_default();
                let head_and_body = respond(path, other);
                let _ = write!(stream, "HTTP/1.1 {head_and_body}");
            }
        });
        port
    };
    let other = serve(
        |path, _| {
            let cors = match path {
                "/open" => "Access-Control-Allow-Origin: *\r\n",
                _ => "",
            };
            format!(
                "200 OK\r\n{cors}Cache-Control: no-store\r\nConnection: close\r\n\
                 Content-Length: 2\r\n\r\nok"
            )
        },
        0,
    );
    let page = serve(
        |path, other| {
            let target = match path {
                "/away" => format!("http://127.0.0.1:{other}/closed"),
                "/away-open" => format!("http://127.0.0.1:{other}/open"),
                "/near" => "/plain".to_string(),
                _ => {
                    return "200 OK\r\nCache-Control: no-store\r\nConnection: close\r\n\
                            Content-Length: 2\r\n\r\nok"
                        .to_string();
                }
            };
            format!(
                "302 Found\r\nLocation: {target}\r\nCache-Control: no-store\r\n\
                 Connection: close\r\nContent-Length: 0\r\n\r\n"
            )
        },
        other,
    );
    let mut rt = runtime_with_profile(
        ProfileContext::ephemeral(),
        &format!("http://127.0.0.1:{page}/"),
    );
    rt.execute(&format!(
        r#"
        const other = 'http://127.0.0.1:{other}';
        const results = {{}}, messages = {{}};
        const show = async (name, input, init) => {{
            try {{
                const r = await fetch(input, init);
                const at = r.url.replace(other, 'other').replace(location.origin, 'page');
                results[name] = [r.type, r.status, at, r.redirected, r.body === null,
                    await r.clone().text(), r.clone().type].join();
            }} catch (e) {{ results[name] = e.name; messages[name] = e.message; }}
        }};
        window.finished = Promise.all([
            show('basic', '/plain#x'),
            show('near', '/near'),
            show('manual', '/near', {{ redirect: 'manual' }}),
            show('error', '/near', {{ redirect: 'error' }}),
            show('cors', other + '/open'),
            show('closed', other + '/closed'),
            show('opaque', other + '/closed', {{ mode: 'no-cors' }}),
            show('request', new Request(other + '/closed', {{ mode: 'no-cors' }})),
            show('same', other + '/open', {{ mode: 'same-origin' }}),
            show('away', '/away'),
            show('awayOpen', '/away-open'),
            show('badMode', '/plain', {{ mode: 'nope' }}),
            show('put', other + '/open', {{ mode: 'no-cors', method: 'PUT' }}),
        ]).then(() => {{ window.done = 'yes'; }});
        "#
    ))
    .expect("script runs");
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline
        && rt.eval_to_string("window.done || ''").as_deref() != Ok("yes")
    {
        rt.tick(Instant::now() + Duration::from_millis(20));
        thread::sleep(Duration::from_millis(5));
    }
    let mut check = |script: &str, expected: &str| {
        assert_eq!(
            rt.eval_to_string(script).as_deref(),
            Ok(expected),
            "{script}"
        );
    };
    check("results.basic", "basic,200,page/plain,false,false,ok,basic");
    check("results.near", "basic,200,page/plain,true,false,ok,basic");
    check(
        "results.manual",
        "opaqueredirect,0,page/near,false,true,,opaqueredirect",
    );
    check("results.error", "TypeError");
    check("results.cors", "cors,200,other/open,false,false,ok,cors");
    check("results.closed", "TypeError");
    check("results.opaque", "opaque,0,,false,true,,opaque");
    check("results.request", "opaque,0,,false,true,,opaque");
    check("results.same", "TypeError");
    check("results.away", "TypeError");
    check("messages.away", "Failed to fetch");
    check("results.awayOpen", "cors,200,other/open,true,false,ok,cors");
    check("results.badMode", "TypeError");
    check("results.put", "TypeError");
    check(
        "const made = new Response('x', { url: 'https://a.com/' }); \
         [made.type, made.url, made.redirected, Response.error().type, Response.error().status, \
          Object.getOwnPropertyNames(made).includes('type'), new Request('/').mode, \
          new Request('/', { redirect: 'manual' }).redirect].join()",
        "default,,false,error,0,false,cors,manual",
    );
    check(
        "try { Response.prototype.type } catch (e) { e.name }",
        "TypeError",
    );
}

#[test]
fn data_urls_are_fetched_without_the_network() {
    let dom = Parser::new("<html><body></body></html>").parse_document();
    let mut rt = V8Runtime::with_capabilities(dom, None, Capabilities::sandboxed());
    rt.set_document_url("https://example.com/");
    rt.execute(
        r#"
        const show = async (url, init) => {
            try {
                const r = await fetch(url, init);
                return [r.type, r.status, r.statusText, r.headers.get('content-type'),
                    r.url === url, await r.text()].join();
            } catch (e) { return e.name; }
        };
        let results;
        Promise.all([
            show('data:application/json;base64,' + btoa('{"a":1}')),
            show('data:,a%20b', { mode: 'same-origin' }),
            show('data:text/html;charset=utf-8,<p>', { method: 'POST', body: 'x' }),
            show('data:no-comma'),
        ]).then(all => { results = all.join('|'); });
        "#,
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && rt.eval_to_string("String(results)").unwrap() == "undefined"
    {
        rt.tick(Instant::now());
        thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(
        rt.eval_to_string("results").unwrap(),
        "basic,200,OK,application/json,true,{\"a\":1}\
         |basic,200,OK,text/plain;charset=US-ASCII,true,a b\
         |basic,200,OK,text/html;charset=utf-8,true,<p>|TypeError"
    );
}
