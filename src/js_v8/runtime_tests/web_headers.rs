use super::web_request::{Case, check};

/// Name, script, and what Chrome answers.
const CASES: &[Case] = &[
    (
        "iterate",
        r#"()=>[...new Headers({B:'2',a:'1'})].join('|')"#,
        r#"a,1|b,2"#,
    ),
    (
        "combine",
        r#"()=>{const h=new Headers([['a','1'],['A','2']]); h.append('a',' 3 '); return h.get('A')+'/'+[...h.keys()]}"#,
        r#"1, 2, 3/a"#,
    ),
    (
        "missing",
        r#"()=>String(new Headers().get('x'))"#,
        r#"null"#,
    ),
    (
        "empty value",
        r#"()=>JSON.stringify(new Headers({x:''}).get('x'))"#,
        r#""""#,
    ),
    (
        "set delete has",
        r#"()=>{const h=new Headers({a:'1'}); h.set('a','2'); h.set('b','3'); h.delete('A'); return [h.has('a'),h.has('B'),h.get('b')].join()}"#,
        r#"false,true,3"#,
    ),
    (
        "cookies",
        r#"()=>{const h=new Headers(); h.append('set-cookie','a=1'); h.append('Set-Cookie','b=2'); h.append('z','1'); return [h.getSetCookie().length,h.get('set-cookie'),[...h].join('|')].join('/')}"#,
        r#"2/a=1, b=2/set-cookie,a=1|set-cookie,b=2|z,1"#,
    ),
    (
        "entries values",
        r#"()=>{const h=new Headers({b:'2',a:'1'}); return [[...h.entries()].join('|'),[...h.values()].join(),h[Symbol.iterator]===h.entries].join('/')}"#,
        r#"a,1|b,2/1,2/true"#,
    ),
    (
        "foreach",
        r#"()=>{const h=new Headers({b:'2',a:'1'}); const o=[]; const me={}; h.forEach(function(v,k,x){o.push(v+k+(x===h)+(this===me))},me); return o.join()}"#,
        r#"1atruetrue,2btruetrue"#,
    ),
    (
        "from headers",
        r#"()=>[...new Headers(new Headers({q:'1'}))].join()"#,
        r#"q,1"#,
    ),
    (
        "from map",
        r#"()=>[...new Headers(new Map([['m','1']]))].join()"#,
        r#"m,1"#,
    ),
    (
        "bad name",
        r#"()=>new Headers({'a b':'1'})"#,
        r#"TypeError"#,
    ),
    (
        "bad value",
        r#"()=>new Headers({a:'1\n2'})"#,
        r#"TypeError"#,
    ),
    ("nul value", r#"()=>new Headers({a:'1\0'})"#, r#"TypeError"#),
    (
        "trim",
        r#"()=>JSON.stringify(new Headers({a:' \t1 2\r\n '}).get('a'))"#,
        r#""1 2""#,
    ),
    (
        "non latin",
        r#"()=>new Headers({a:'\u4e2d'})"#,
        r#"TypeError"#,
    ),
    (
        "latin1",
        r#"()=>new Headers({a:'\xe9'}).get('a').length"#,
        r#"1"#,
    ),
    ("short pair", r#"()=>new Headers([['a']])"#, r#"TypeError"#),
    ("string init", r#"()=>new Headers('abc')"#, r#"TypeError"#),
    ("number init", r#"()=>new Headers(1)"#, r#"TypeError"#),
    ("null init", r#"()=>new Headers(null)"#, r#"TypeError"#),
    (
        "own names",
        r#"()=>Object.getOwnPropertyNames(new Headers({a:'1'})).length"#,
        r#"0"#,
    ),
    (
        "proto names",
        r#"()=>Object.getOwnPropertyNames(Headers.prototype).sort().join()"#,
        r#"append,constructor,delete,entries,forEach,get,getSetCookie,has,keys,set,values"#,
    ),
    ("tag", r#"()=>String(new Headers())"#, r#"[object Headers]"#),
    (
        "iterator tag",
        r#"()=>String(new Headers().keys())"#,
        r#"[object Headers Iterator]"#,
    ),
    ("no new", r#"()=>Headers()"#, r#"TypeError"#),
    ("get noargs", r#"()=>new Headers().get()"#, r#"TypeError"#),
    ("get bad", r#"()=>new Headers().get('a b')"#, r#"TypeError"#),
    (
        "receiver",
        r#"()=>Headers.prototype.get.call({},'a')"#,
        r#"TypeError"#,
    ),
    (
        "foreach bad",
        r#"()=>new Headers().forEach(1)"#,
        r#"TypeError"#,
    ),
    (
        "live",
        r#"()=>{const h=new Headers({a:'1',c:'3'}); const o=[]; for(const [k] of h){o.push(k); if(k==='a') h.set('b','2')} return o.join()}"#,
        r#"a,b,c"#,
    ),
    (
        "forbidden",
        r#"()=>{const h=new Request('/a',{headers:{cookie:'x',host:'y',origin:'z','sec-a':'1','proxy-b':'2',ok:'3'}}).headers; h.set('cookie','q'); return [...h].join('|')}"#,
        r#"ok,3"#,
    ),
    (
        "plain keeps cookie",
        r#"()=>new Headers({cookie:'x'}).get('cookie')"#,
        r#"x"#,
    ),
    (
        "nocors",
        r#"()=>[...new Request('/a',{mode:'no-cors',headers:{'x-a':'1',accept:'text/html','content-type':'application/json'}}).headers].join('|')"#,
        r#"accept,text/html"#,
    ),
    (
        "response immutable",
        r#"async()=>{const r=await fetch('data:,a'); r.headers.set('a','1')}"#,
        r#"TypeError"#,
    ),
    (
        "error immutable",
        r#"()=>Response.error().headers.set('a','1')"#,
        r#"TypeError"#,
    ),
    (
        "response mutable",
        r#"()=>{const r=new Response('',{headers:{'set-cookie':'a',b:'1'}}); r.headers.set('c','2'); return [...r.headers].join('|')}"#,
        r#"b,1|c,2|content-type,text/plain;charset=UTF-8"#,
    ),
    (
        "response copy",
        r#"()=>{const h=new Headers({a:'1'}); const r=new Response('',{headers:h}); h.set('a','2'); return [r.headers===h,r.headers.get('a')].join()}"#,
        r#"false,1"#,
    ),
    (
        "response ctype",
        r#"()=>[...new Response('x').headers].join('|')"#,
        r#"content-type,text/plain;charset=UTF-8"#,
    ),
    (
        "override",
        r#"()=>{const h=new Headers({a:'1'}); h[Symbol.iterator]=function*(){yield ['b','2']}; return [...new Headers(h)].join()}"#,
        r#"b,2"#,
    ),
    (
        "symbol",
        r#"()=>new Headers({[Symbol('a')]:'1'})"#,
        r#"TypeError"#,
    ),
    (
        "length",
        r#"()=>['append','delete','get','getSetCookie','has','set','forEach','entries'].map(k=>Headers.prototype[k].length).join()+Headers.length"#,
        r#"2,1,1,0,1,2,1,00"#,
    ),
];

#[test]
fn headers_behave_as_in_chrome() {
    check(CASES);
}
