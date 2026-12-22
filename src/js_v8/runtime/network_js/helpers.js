function __aurora_request_url__(input) {
    var raw = input;
    if (input && typeof input === 'object' && typeof input.url === 'string') {
        raw = input.url;
    }
    raw = String(raw || '');
    var base = globalThis.location && globalThis.location.href;
    try {
        if (base && /^https?:/i.test(base)) {
            return new URL(raw, base).href;
        }
        return new URL(raw).href;
    } catch (e) {
        if (raw.indexOf('//') === 0 && globalThis.location && globalThis.location.protocol &&
            /^https?:$/i.test(globalThis.location.protocol)) {
            return globalThis.location.protocol + raw;
        }
        if (raw.charAt(0) === '/' && globalThis.location && globalThis.location.origin &&
            globalThis.location.origin !== 'null') {
            return globalThis.location.origin + raw;
        }
        return raw;
    }
}

function __aurora_copy_headers__(target, init) {
    if (!init) return target;
    if (Array.isArray(init)) {
        for (var i = 0; i < init.length; i++) {
            if (init[i] && init[i].length >= 2) target.append(init[i][0], init[i][1]);
        }
        return target;
    }
    if (typeof init.forEach === 'function') {
        init.forEach(function(value, name) { target.set(name, value); });
        return target;
    }
    for (var name in init) {
        if (Object.prototype.hasOwnProperty.call(init, name)) target.set(name, init[name]);
    }
    return target;
}

function __aurora_serialize_headers__(headers) {
    var fields = [];
    __aurora_copy_headers__({
        set: function(name, value) {
            fields.push(encodeURIComponent(String(name).toLowerCase()) + '=' +
                encodeURIComponent(String(value)));
        },
        append: function(name, value) { this.set(name, value); }
    }, headers);
    return fields.join('&');
}

function __aurora_deserialize_headers__(encoded) {
    var headers = new Headers();
    if (!encoded) return headers;
    String(encoded).split('&').forEach(function(field) {
        if (!field) return;
        var eq = field.indexOf('=');
        var name = decodeURIComponent(eq >= 0 ? field.slice(0, eq) : field);
        var value = decodeURIComponent(eq >= 0 ? field.slice(eq + 1) : '');
        headers.append(name, value);
    });
    return headers;
}

// Binary bodies reach Rust as bytes; everything else as text.
var __aurora_utf8_decoder__ = new TextDecoder();
var __aurora_utf8_encoder__ = new TextEncoder();

function __aurora_request_body__(body) {
    if (body == null) return '';
    if (body instanceof ArrayBuffer || ArrayBuffer.isView(body)) return body;
    if (typeof Blob === 'function' && body instanceof Blob && body._bytes instanceof Uint8Array) {
        return body._bytes;
    }
    return String(body);
}

function __aurora_to_array_buffer__(body) {
    if (body == null) return new ArrayBuffer(0);
    if (body instanceof ArrayBuffer) return body.slice(0);
    if (ArrayBuffer.isView(body)) {
        return body.buffer.slice(body.byteOffset, body.byteOffset + body.byteLength);
    }
    if (typeof Blob === 'function' && body instanceof Blob && body._bytes instanceof Uint8Array) {
        var b = body._bytes;
        return b.buffer.slice(b.byteOffset, b.byteOffset + b.byteLength);
    }
    var encoded = __aurora_utf8_encoder__.encode(String(body));
    return encoded.buffer.slice(encoded.byteOffset, encoded.byteOffset + encoded.byteLength);
}

function __aurora_result_bytes__(result) {
    if (result && result.bodyBytes instanceof ArrayBuffer) {
        return result.bodyBytes;
    }
    return __aurora_to_array_buffer__(result && result.body != null ? String(result.body) : '');
}

function __aurora_result_text__(result) {
    if (result && result.bodyBytes instanceof ArrayBuffer) {
        return __aurora_utf8_decoder__.decode(result.bodyBytes);
    }
    return result && result.body != null ? String(result.body) : '';
}

function __aurora_abort_reason__(signal) {
    if (signal && signal.reason !== undefined) return signal.reason;
    if (typeof DOMException === 'function') {
        return new DOMException('The operation was aborted.', 'AbortError');
    }
    var err = new Error('The operation was aborted.');
    err.name = 'AbortError';
    return err;
}

function __aurora_create_wire_stream__(id, signal) {
    var done = false;
    var timer = null;
    var ctrlRef = null;
    function cleanup() {
        if (timer !== null) {
            clearTimeout(timer);
            timer = null;
        }
        if (signal && typeof signal.removeEventListener === 'function') {
            signal.removeEventListener('abort', onAbort);
        }
    }
    function onAbort() {
        if (done) return;
        done = true;
        cleanup();
        if (typeof __aurora.__aurora_fetch_abort__ === 'function') {
            try { __aurora.__aurora_fetch_abort__(id); } catch (e) {}
        }
        if (ctrlRef) ctrlRef.error(__aurora_abort_reason__(signal));
    }
    return new ReadableStream({
        start: function(controller) {
            ctrlRef = controller;
            if (signal) {
                if (signal.aborted) {
                    onAbort();
                } else if (typeof signal.addEventListener === 'function') {
                    signal.addEventListener('abort', onAbort, { once: true });
                }
            }
        },
        pull: function(controller) {
            if (done) return Promise.resolve();
            return new Promise(function(resolve) {
                function step() {
                    timer = null;
                    if (done) { resolve(); return; }
                    var chunk;
                    try {
                        chunk = __aurora.__aurora_fetch_read__(id);
                    } catch (e) {
                        done = true;
                        cleanup();
                        controller.error(e);
                        resolve();
                        return;
                    }
                    if (chunk === null) {
                        timer = setTimeout(step, 4);
                        return;
                    }
                    if (chunk.error) {
                        done = true;
                        cleanup();
                        controller.error(new Error(chunk.error));
                        resolve();
                        return;
                    }
                    if (chunk.done) {
                        done = true;
                        cleanup();
                        controller.close();
                        resolve();
                        return;
                    }
                    controller.enqueue(new Uint8Array(chunk.bytes));
                    resolve();
                }
                step();
            });
        },
        cancel: function() {
            if (done) return;
            done = true;
            cleanup();
            if (typeof __aurora.__aurora_fetch_abort__ === 'function') {
                try { __aurora.__aurora_fetch_abort__(id); } catch (e) {}
            }
        }
    });
}

function __aurora_request_async__(url, method, body, headers, signal, credentials, mode, redirect) {
    return new Promise(function(resolve, reject) {
        if (signal && signal.aborted) {
            reject(__aurora_abort_reason__(signal));
            return;
        }
        var id;
        try {
            id = __aurora.__aurora_fetch_start__(url, method, body, headers, credentials,
                mode, redirect);
        } catch (error) {
            reject(error);
            return;
        }
        var settled = false;
        var timer = null;
        function cleanup() {
            if (timer !== null) {
                clearTimeout(timer);
                timer = null;
            }
            if (signal && typeof signal.removeEventListener === 'function') {
                signal.removeEventListener('abort', onAbort);
            }
        }
        function onAbort() {
            if (settled) return;
            settled = true;
            cleanup();
            if (typeof __aurora.__aurora_fetch_abort__ === 'function') {
                try { __aurora.__aurora_fetch_abort__(id); } catch (e) {}
            }
            reject(__aurora_abort_reason__(signal));
        }
        if (signal && typeof signal.addEventListener === 'function') {
            signal.addEventListener('abort', onAbort, { once: true });
        }
        function poll() {
            timer = null;
            if (settled) return;
            var result;
            try { result = __aurora.__aurora_fetch_poll__(id); }
            catch (error) {
                settled = true;
                cleanup();
                reject(error);
                return;
            }
            if (result === null) {
                timer = setTimeout(poll, 4);
                return;
            }
            settled = true;
            cleanup();
            resolve(result);
        }
        timer = setTimeout(poll, 0);
    });
}
