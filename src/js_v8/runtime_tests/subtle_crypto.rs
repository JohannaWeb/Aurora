use super::blank_dom;
use crate::js_engine::{EventLoopScheduler, JsRuntime};
use crate::js_v8::V8Runtime;

fn settle(runtime: &mut V8Runtime, script: &str) -> String {
    runtime
        .execute(&format!("globalThis.result = 'pending'; {script}"))
        .expect("script runs");
    runtime.tick(std::time::Instant::now());
    runtime.eval_to_string("result").expect("result")
}

#[test]
fn subtle_crypto_has_webidl_shape() {
    let mut runtime = V8Runtime::new(blank_dom());
    let result = runtime.eval_to_string(
        r#"
        const ops = ['digest', 'encrypt', 'decrypt', 'sign', 'verify', 'generateKey',
            'deriveKey', 'deriveBits', 'importKey', 'exportKey', 'wrapKey', 'unwrapKey'];
        const proto = SubtleCrypto.prototype;
        const shapes = ops.map(name => proto[name].name === name
            && !Object.prototype.hasOwnProperty.call(proto[name], 'prototype'));
        let constructs = 'no';
        try { new SubtleCrypto(); } catch (e) { constructs = e.name; }
        let keyConstructs = 'no';
        try { new CryptoKey(); } catch (e) { keyConstructs = e.name; }
        [
            crypto.subtle === crypto.subtle,
            crypto.subtle instanceof SubtleCrypto,
            Object.prototype.toString.call(crypto.subtle),
            Object.getOwnPropertyDescriptor(Crypto.prototype, 'subtle').get.name,
            Object.keys(window).includes('SubtleCrypto'),
            shapes.every(Boolean),
            ops.map(name => proto[name].length).join(''),
            constructs,
            keyConstructs,
        ].join('|')
        "#,
    );
    assert_eq!(
        result,
        Ok("true|true|[object SubtleCrypto]|get subtle|false|true|233343525247|TypeError|TypeError".to_string())
    );
}

#[test]
fn digest_hashes_buffer_sources_with_the_sha_family() {
    let mut runtime = V8Runtime::new(blank_dom());
    let result = settle(
        &mut runtime,
        r#"
        const hex = b => [...new Uint8Array(b)].map(x => x.toString(16).padStart(2, '0')).join('');
        const abc = new TextEncoder().encode('abc');
        const offset = new Uint8Array([0, 0x61, 0x62, 0x63, 0]).subarray(1, 4);
        Promise.all([
            crypto.subtle.digest('SHA-256', abc).then(hex),
            crypto.subtle.digest({ name: 'sha-1' }, abc.buffer).then(hex),
            crypto.subtle.digest('SHA-384', new ArrayBuffer(0)).then(b => b.byteLength),
            crypto.subtle.digest('SHA-512', new DataView(abc.buffer)).then(b => b instanceof ArrayBuffer && b.byteLength),
            crypto.subtle.digest('SHA-256', offset).then(hex),
        ]).then(r => { result = r.join('|'); });
        "#,
    );
    let abc_sha256 = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    assert_eq!(
        result,
        format!("{abc_sha256}|a9993e364706816aba3e25717850c26c9cd0d89d|48|64|{abc_sha256}")
    );
}

#[test]
fn subtle_crypto_rejects_bad_arguments_and_unsupported_operations() {
    let mut runtime = V8Runtime::new(blank_dom());
    let result = settle(
        &mut runtime,
        r#"
        const outcome = f => {
            try {
                return f().then(() => 'resolved', e => e.name + (e instanceof DOMException ? '/dom' : ''));
            } catch (e) {
                return Promise.resolve('threw ' + e.name);
            }
        };
        const data = new Uint8Array(1);
        Promise.all([
            outcome(() => crypto.subtle.digest('MD5', data)),
            outcome(() => crypto.subtle.digest({}, data)),
            outcome(() => crypto.subtle.digest('SHA-256', 'text')),
            outcome(() => crypto.subtle.digest({ get name() { throw new RangeError(); } }, data)),
            outcome(() => SubtleCrypto.prototype.digest.call({}, 'SHA-256', data)),
            outcome(() => crypto.subtle.importKey('raw', data, 'HMAC', false, ['sign'])),
            outcome(() => crypto.subtle.generateKey('AES-GCM', false, ['encrypt'])),
        ]).then(r => { result = r.join('|'); });
        "#,
    );
    assert_eq!(
        result,
        "NotSupportedError/dom|TypeError|TypeError|RangeError|TypeError|NotSupportedError/dom|NotSupportedError/dom"
    );
}
