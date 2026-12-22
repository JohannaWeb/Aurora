use super::*;
use crate::js_engine::{EventLoopScheduler, JsRuntime, NavigationHost};

/// Name, script, and what Chrome answers.
pub(super) type Case = (&'static str, &'static str, &'static str);

const CASES: &[Case] = &[
    (
        "merge",
        r#"()=>{const r=new Request('/a',{method:'POST',body:'x',headers:{a:'1'}}); return H(new Request(r,{headers:{b:'2'}}).headers)}"#,
        r#"b,2"#,
    ),
    (
        "ctype",
        r#"()=>H(new Request('/a',{method:'POST',body:'x'}).headers)"#,
        r#"content-type,text/plain;charset=UTF-8"#,
    ),
    (
        "usp",
        r#"()=>H(new Request('/a',{method:'POST',body:new URLSearchParams('a=1')}).headers)"#,
        r#"content-type,application/x-www-form-urlencoded;charset=UTF-8"#,
    ),
    (
        "blob",
        r#"()=>H(new Request('/a',{method:'POST',body:new Blob(['a'],{type:'a/b'})}).headers)"#,
        r#"content-type,a/b"#,
    ),
    (
        "bytes",
        r#"()=>H(new Request('/a',{method:'POST',body:new Uint8Array(2)}).headers)"#,
        r#""#,
    ),
    (
        "defaults",
        r#"()=>{const r=new Request('/a#f'); return ['method','url','destination','referrer','referrerPolicy','mode','credentials','cache','redirect','integrity','keepalive','duplex','bodyUsed','body'].map(k=>k+':'+r[k]).join('|')+'|'+r.signal+'|'+Object.getOwnPropertyNames(r).length}"#,
        r#"method:GET|url:https://example.com/a#f|destination:|referrer:about:client|referrerPolicy:|mode:cors|credentials:same-origin|cache:default|redirect:follow|integrity:|keepalive:false|duplex:half|bodyUsed:false|body:null|[object AbortSignal]|0"#,
    ),
    (
        "methods",
        r#"()=>['get','post','patch','PuT','custom'].map(m=>new Request('/a',{method:m}).method).join()"#,
        r#"GET,POST,patch,PUT,custom"#,
    ),
    (
        "trace",
        r#"()=>new Request('/a',{method:'trace'})"#,
        r#"TypeError"#,
    ),
    (
        "getbody",
        r#"()=>new Request('/a',{body:'x'})"#,
        r#"TypeError"#,
    ),
    (
        "emptybody",
        r#"()=>new Request('/a',{body:''})"#,
        r#"TypeError"#,
    ),
    (
        "creds",
        r#"()=>new Request('https://u:p@a.com/')"#,
        r#"TypeError"#,
    ),
    (
        "objurl",
        r#"()=>new Request({url:'/zz'}).url"#,
        r#"https://example.com/[object%20Object]"#,
    ),
    (
        "stream",
        r#"()=>new Request('/a',{method:'POST',body:new ReadableStream()})"#,
        r#"TypeError"#,
    ),
    (
        "used",
        r#"async()=>{const r=new Request('/a',{method:'POST',body:'x'}); const b=r.body; const u0=r.bodyUsed; await null; const u1=r.bodyUsed; const q=new Request(r); return [u0,u1,r.bodyUsed,q.bodyUsed,await q.text(),q.bodyUsed].join()}"#,
        r#"false,false,true,false,x,true"#,
    ),
    (
        "reuse",
        r#"async()=>{const r=new Request('/a',{method:'POST',body:'x'}); await r.text(); new Request(r)}"#,
        r#"TypeError"#,
    ),
    (
        "twice",
        r#"async()=>{const r=new Request('/a',{method:'POST',body:'x'}); await r.text(); await r.text()}"#,
        r#"TypeError"#,
    ),
    (
        "nobody",
        r#"async()=>{const r=new Request('/a'); return [JSON.stringify(await r.text()),r.bodyUsed].join()}"#,
        r#""",false"#,
    ),
    (
        "clone",
        r#"async()=>{const r=new Request('/a',{method:'POST',body:'xy',cache:'no-store'}); const c=r.clone(); return [c instanceof Request,c.cache,c.headers===r.headers,await c.text(),await r.text(),c.bodyUsed].join()}"#,
        r#"true,no-store,false,xy,xy,true"#,
    ),
    (
        "cloneused",
        r#"async()=>{const r=new Request('/a',{method:'POST',body:'x'}); await r.text(); r.clone()}"#,
        r#"TypeError"#,
    ),
    (
        "stream clone",
        r#"async()=>{const s=new Response('abc').body; const r=new Request('/a',{method:'POST',body:s,duplex:'half'}); const c=r.clone(); return [await c.text(),await r.text()].join()}"#,
        r#"abc,abc"#,
    ),
    (
        "override",
        r#"async()=>{const r=new Request('data:application/json,[1]'); for(const [k,v] of [['url','https://example.invalid/'],['method','POST'],['bodyUsed',true],['mode','same-origin'],['body',new ReadableStream()]]) Object.defineProperty(r,k,{get(){return v}}); return (await fetch(r)).text()}"#,
        r#"[1]"#,
    ),
    (
        "fetch used",
        r#"async()=>{const r=new Request('data:,a',{method:'POST',body:'x'}); await fetch(r); const u=r.bodyUsed; let e='none'; try{await fetch(r)}catch(x){e=x.name} return [u,e].join()}"#,
        r#"true,TypeError"#,
    ),
    (
        "nav",
        r#"()=>new Request('/a',{mode:'navigate'})"#,
        r#"TypeError"#,
    ),
    ("receiver", r#"()=>Request.prototype.url"#, r#"TypeError"#),
    (
        "read receiver",
        r#"()=>Request.prototype.text()"#,
        r#"TypeError"#,
    ),
    ("noargs", r#"()=>new Request()"#, r#"TypeError"#),
    (
        "sub",
        r#"()=>{class R extends Request{}; const r=new R('/q'); return [r instanceof R,r.method,Object.prototype.toString.call(r)].join()}"#,
        r#"true,GET,[object Request]"#,
    ),
    (
        "body getter",
        r#"()=>{const r=new Request('/a',{method:'POST',body:'x'}); return [r.body===r.body,r.body.locked].join()}"#,
        r#"true,false"#,
    ),
    (
        "signal",
        r#"()=>{const c=new AbortController(); const r=new Request('/a',{signal:c.signal}); c.abort(); return [r.signal.aborted, new Request('/a',{signal:null}).signal.aborted].join()}"#,
        r#"true,false"#,
    ),
    (
        "badsignal",
        r#"()=>new Request('/a',{signal:1})"#,
        r#"TypeError"#,
    ),
    (
        "json null init",
        r#"()=>new Request('/a',null).method"#,
        r#"GET"#,
    ),
    (
        "badinit",
        r#"()=>new Request('/a',1).method"#,
        r#"TypeError"#,
    ),
    ("fetch noargs", r#"()=>fetch()"#, r#"TypeError"#),
];

#[test]
fn requests_behave_as_in_chrome() {
    check(CASES);
}

/// Runs every case's script, which may be asynchronous or throw.
pub(super) fn check(cases: &[Case]) {
    let mut rt = V8Runtime::new(blank_dom());
    rt.set_document_url("https://example.com/");
    let calls: String = cases
        .iter()
        .map(|(name, script, _)| format!("await run('{name}', {script});\n"))
        .collect();
    rt.execute(&format!(
        r#"
        const results = {{}};
        const H = headers => {{
            const fields = [];
            headers.forEach((value, name) => fields.push(name + ',' + value));
            return fields.join('|');
        }};
        const run = async (name, test) => {{
            try {{ results[name] = String(await test()); }}
            catch (e) {{ results[name] = e.name; }}
        }};
        (async () => {{ {calls} results.done = 'yes'; }})();
        "#
    ))
    .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while rt.eval_to_string("String(results.done)").unwrap() != "yes"
        && std::time::Instant::now() < deadline
    {
        rt.tick(std::time::Instant::now());
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let differences: Vec<String> = cases
        .iter()
        .filter_map(|(name, _, expected)| {
            let actual = rt
                .eval_to_string(&format!("String(results['{name}'])"))
                .unwrap();
            (actual != *expected).then(|| format!("{name}: {actual} instead of {expected}"))
        })
        .collect();
    assert!(differences.is_empty(), "{}", differences.join("\n"));
}
