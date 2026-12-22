use super::*;

fn eval(source: &str) -> String {
    let mut runtime = V8Runtime::new(blank_dom());
    runtime.eval_to_string(source).expect("script")
}

#[test]
fn a_query_is_kept_as_written() {
    assert_eq!(
        eval(
            r#"
            const url = new URL('https://a.example/p?q=a%20b&flag&&c=%7E*&d=x+y');
            const before = url.href;
            const read = [...url.searchParams].map(p => p.join('=')).join(';');
            [before === 'https://a.example/p?q=a%20b&flag&&c=%7E*&d=x+y',
             url.href === before, url.search, read].join(' | ')
            "#
        ),
        "true | true | ?q=a%20b&flag&&c=%7E*&d=x+y | q=a b;flag=;c=~*;d=x y"
    );
}

#[test]
fn requests_keep_their_query_as_written() {
    assert_eq!(
        eval(r#"new Request('https://a.example/v?sig=a%20b&ump&x=%2C').url"#),
        "https://a.example/v?sig=a%20b&ump&x=%2C"
    );
}

#[test]
fn a_url_and_its_search_params_follow_each_other() {
    assert_eq!(
        eval(
            r#"
            const url = new URL('https://a.example/?a=1&b=2#top');
            const params = url.searchParams;
            const log = [];
            params.append('c', 'x y');
            log.push(url.href);
            url.search = '?d=4';
            log.push(params.toString(), params === url.searchParams);
            params.delete('d');
            log.push(url.href);
            url.href = 'https://b.example/?e=5';
            log.push(params.get('e'), params.size);
            log.join(' | ')
            "#
        ),
        "https://a.example/?a=1&b=2&c=x+y#top | d=4 | true | https://a.example/#top | 5 | 1"
    );
}

#[test]
fn urls_are_parsed_and_invalid_ones_throw() {
    assert_eq!(
        eval(
            r#"
            const fails = f => { try { f(); return 'no error'; } catch (e) { return e.name; } };
            const url = new URL('HTTPS://User:Pw@EXAMPLE.com:443/a/./b/../c d?q#h');
            const kept = new URL('https://a.example/');
            const setError = fails(() => { kept.href = '//'; });
            kept.port = '8080';
            kept.protocol = 'nonsense:';
            [url.href, url.host, url.port === '', url.origin,
             fails(() => new URL('/relative')), fails(() => new URL('https://a b/')),
             fails(() => URL('https://a.example/')), fails(() => new URL()),
             setError, kept.href, URL.canParse('x', 'https://a.example/'),
             URL.canParse('x'), URL.parse('x'), URL.parse('x', 'https://a.example/').href,
             JSON.stringify({ url })].join(' | ')
            "#
        ),
        "https://User:Pw@example.com/a/c%20d?q#h | example.com | true | https://example.com \
         | TypeError | TypeError | TypeError | TypeError | TypeError | https://a.example:8080/ \
         | true | false |  | https://a.example/x \
         | {\"url\":\"https://User:Pw@example.com/a/c%20d?q#h\"}"
    );
}

#[test]
fn search_params_take_every_kind_of_init() {
    assert_eq!(
        eval(
            r#"
            const of = init => String(new URLSearchParams(init));
            const fails = init => { try { return of(init); } catch (e) { return e.name; } };
            const form = new URLSearchParams('?a=1&a=2');
            [of(), of('?a=b'), of({ b: 1, a: null }), of([['x', 'y'], ['x', 'z']]),
             of(new Map([['m', 'n']])), of(form), of(null),
             fails([['only']]), fails([1]), fails({ [Symbol.iterator]: 1 })].join(' | ')
            "#
        ),
        " | a=b | b=1&a=null | x=y&x=z | m=n | a=1&a=2 | null= | TypeError | TypeError | TypeError"
    );
}

#[test]
fn search_params_list_operations() {
    assert_eq!(
        eval(
            r#"
            const params = new URLSearchParams('b=1&a=2&b=3&c=4&b=5');
            const log = [params.has('b', '3'), params.has('b', '9'), params.has('b', undefined)];
            params.set('b', '0');
            log.push(String(params));
            params.append('a', '1');
            params.sort();
            log.push(String(params));
            params.delete('a', '2');
            log.push(String(params), params.get('zz'), params.getAll('a').length);
            const seen = [];
            params.forEach(function (value, name, all) {
                seen.push(name + value + (all === params) + this.tag);
                if (name === 'a') params.append('z', '9');
            }, { tag: '!' });
            log.push(seen.join(','));
            log.join(' | ')
            "#
        ),
        "true | false | true | b=0&a=2&c=4 | a=2&a=1&b=0&c=4 | a=1&b=0&c=4 |  | 1 \
         | a1true!,b0true!,c4true!,z9true!"
    );
}

#[test]
fn search_params_iterators_are_live_and_shaped_like_webidl() {
    assert_eq!(
        eval(
            r#"
            const params = new URLSearchParams('a=1&b=2');
            const iterator = params.entries();
            const first = iterator.next().value.join('=');
            params.append('c', '3');
            const rest = [...iterator].map(p => p.join('=')).join('&');
            const parent = Object.getPrototypeOf(Object.getPrototypeOf(iterator));
            const arrays = Object.getPrototypeOf(Object.getPrototypeOf([][Symbol.iterator]()));
            [first, rest, iterator.next().done, [...params.keys()].join(''),
             [...params.values()].join(''), parent === arrays, String(iterator),
             params.entries === params[Symbol.iterator],
             Object.keys(URLSearchParams.prototype).includes('size')].join(' | ')
            "#
        ),
        "a=1 | b=2&c=3 | true | abc | 123 | true | [object URLSearchParams Iterator] | true | true"
    );
}

#[test]
fn url_objects_have_no_own_properties_and_check_their_receiver() {
    assert_eq!(
        eval(
            r#"
            const fails = f => { try { f(); return 'no error'; } catch (e) { return e.name; } };
            const url = new URL('https://a.example/?a=1');
            const href = Object.getOwnPropertyDescriptor(URL.prototype, 'href');
            [Object.getOwnPropertyNames(url).length,
             Object.getOwnPropertyNames(url.searchParams).length,
             String(Object.prototype.toString.call(url)), URL.length, URLSearchParams.length,
             href.get.name, href.set.name, fails(() => href.get.call({})),
             fails(() => URLSearchParams.prototype.get.call(url, 'a')),
             typeof URL.createObjectURL, typeof URL.revokeObjectURL].join(' | ')
            "#
        ),
        "0 | 0 | [object URL] | 1 | 0 | get href | set href | TypeError | TypeError | function \
         | function"
    );
}
