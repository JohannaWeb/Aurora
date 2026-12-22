globalThis.fetch = function(url, options) {
    var method = (options && options.method)
        ? options.method.toUpperCase()
        : (url && typeof url === 'object' && url.method ? String(url.method).toUpperCase() : 'GET');
    var requestUrl = __aurora_request_url__(url);
    var rawBody = options && options.body != null
        ? options.body
        : (url && typeof url === 'object' ? url.body : null);
    var requestHeaders = new Headers(url && typeof url === 'object' ? url.headers : null);
    __aurora_copy_headers__(requestHeaders, options && options.headers);
    var signal = (options && options.signal) || (url && typeof url === 'object' ? url.signal : null);
    var credentials = String((options && options.credentials) ||
        (url && typeof url === 'object' && url.credentials) || 'same-origin');
    function sendWithBody(bodyValue) {
        var requestBody = __aurora_request_body__(bodyValue);
        if (__aurora.__aurora_debug_youtube__) {
            console.log('[yt-net] fetch ' + method + ' ' + requestUrl);
        }
        return __aurora_request_async__(
            requestUrl,
            method,
            requestBody,
            __aurora_serialize_headers__(requestHeaders),
            signal,
            credentials,
            url,
            options
        ).then(function(result) {
            if (result.ok) {
                var status = result.status;
                var headers = __aurora_deserialize_headers__(result.headers);
                if (result.streaming) {
                    if (status === 204 || status === 304) {
                        if (typeof __aurora.__aurora_fetch_abort__ === 'function') {
                            try { __aurora.__aurora_fetch_abort__(result.id); } catch (e) {}
                        }
                        return __aurora.__aurora_describe_response__(new Response(null, {
                            status: status,
                            statusText: result.statusText || String(status),
                            headers: headers
                        }), result);
                    }
                    var wireStream = __aurora_create_wire_stream__(result.id, signal);
                    return __aurora.__aurora_describe_response__(new Response(wireStream, {
                        status: status,
                        statusText: result.statusText || String(status),
                        headers: headers
                    }), result);
                }
                var bytes = __aurora_result_bytes__(result);
                if (__aurora.__aurora_debug_youtube__) {
                    console.log('[yt-net] fetch-done status=' + status +
                        ' bytes=' + bytes.byteLength + ' ' + requestUrl);
                }
                return __aurora.__aurora_describe_response__(new Response(null, {
                    status: status,
                    statusText: result.statusText || (status ? String(status) : ''),
                    headers: headers,
                    _ownedBytes: bytes,
                    _hasBody: status !== 0 && status !== 204 && status !== 304
                }), result);
            } else {
                if (__aurora.__aurora_debug_youtube__) {
                    console.log('[yt-net] fetch-fail status=' + result.status +
                        ' error=' + (result.error || '') + ' ' + requestUrl);
                }
                throw new TypeError(result.error || ("Network error " + result.status));
            }
        }, function(e) {
            if (__aurora.__aurora_debug_youtube__) {
                console.log('[yt-net] fetch-throw ' + requestUrl + ' ' + e);
            }
            throw e;
        });
    }
    if (typeof ReadableStream === 'function' && rawBody instanceof ReadableStream) {
        return __aurora_read_stream_bytes__(rawBody).then(function(buf) {
            return sendWithBody(new Uint8Array(buf));
        });
    }
    return sendWithBody(rawBody);
};

globalThis.Headers = function(init) {
    var m = {};
    this._m = m;
    this.get = function(k) { return m[(''+k).toLowerCase()] || null; };
    this.set = function(k, v) { m[(''+k).toLowerCase()] = ''+v; };
    this.has = function(k) { return (''+k).toLowerCase() in m; };
    this.append = function(k, v) {
        k = (''+k).toLowerCase();
        m[k] = k in m ? m[k] + ', ' + v : ''+v;
    };
    this.delete = function(k) { delete m[(''+k).toLowerCase()]; };
    this.forEach = function(fn) { for (var k in m) fn(m[k], k, this); };
    __aurora_copy_headers__(this, init);
};
globalThis.Request = function(url, init) {
    this.url = __aurora_request_url__(url);
    this.method = (init && init.method) || (url && url.method) || 'GET';
    this.body = init && init.body != null ? init.body : (url && url.body != null ? url.body : null);
    this.headers = new Headers(url && url.headers);
    __aurora_copy_headers__(this.headers, init && init.headers);
    this.signal = (init && init.signal) || (url && url.signal) || null;
    this.credentials = String((init && init.credentials) || (url && url.credentials) || 'same-origin');
    __aurora.__aurora_init_request__(this, url, init);
};
function __aurora_read_stream_bytes__(stream) {
    var reader = stream.getReader();
    var chunks = [];
    var total = 0;
    function step() {
        return reader.read().then(function(res) {
            if (res.done) {
                var out = new Uint8Array(total);
                var offset = 0;
                for (var i = 0; i < chunks.length; i++) {
                    out.set(chunks[i], offset);
                    offset += chunks[i].byteLength;
                }
                return out.buffer;
            }
            var v = res.value;
            var bytes;
            if (v instanceof Uint8Array) {
                bytes = v;
            } else if (v instanceof ArrayBuffer) {
                bytes = new Uint8Array(v);
            } else if (ArrayBuffer.isView(v)) {
                bytes = new Uint8Array(v.buffer, v.byteOffset, v.byteLength);
            } else if (v != null) {
                bytes = __aurora_utf8_encoder__.encode(String(v));
            } else {
                bytes = new Uint8Array(0);
            }
            chunks.push(bytes);
            total += bytes.byteLength;
            return step();
        });
    }
    return step();
}
globalThis.Response = function Response(body, init) {
    var isStream = typeof ReadableStream === 'function' && body instanceof ReadableStream;
    this._hasBody = isStream || (init && init._ownedBytes instanceof ArrayBuffer && init._hasBody !== false) || body != null;
    this._stream = isStream ? body : undefined;
    this._bytes = isStream
        ? null
        : ((init && init._ownedBytes instanceof ArrayBuffer)
            ? init._ownedBytes
            : __aurora_to_array_buffer__(body));
    this.status = (init && init.status != null) ? Number(init.status) : 200;
    this.statusText = (init && init.statusText != null) ? String(init.statusText) : '';
    this.ok = this.status >= 200 && this.status < 300;
    this.headers = (init && init.headers instanceof Headers)
        ? init.headers
        : new Headers(init && init.headers);
    this.bodyUsed = false;
};
Object.defineProperty(globalThis.Response.prototype, 'body', {
    get: function() {
        if (!this._hasBody) return null;
        if (this._stream === undefined) {
            var self = this;
            var buf = this._bytes || new ArrayBuffer(0);
            this._stream = new ReadableStream({
                pull: function(controller) {
                    self.bodyUsed = true;
                    if (buf.byteLength > 0) {
                        controller.enqueue(new Uint8Array(buf.slice(0)));
                    }
                    controller.close();
                }
            });
        }
        return this._stream;
    },
    enumerable: true,
    configurable: true
});
globalThis.Response.prototype._consumeBytes = function() {
    this.bodyUsed = true;
    if (this._bytes === null && this._stream) {
        return __aurora_read_stream_bytes__(this._stream);
    }
    return Promise.resolve((this._bytes || new ArrayBuffer(0)).slice(0));
};
globalThis.Response.prototype.arrayBuffer = function() {
    return this._consumeBytes();
};
globalThis.Response.prototype.bytes = function() {
    return this._consumeBytes().then(function(buf) { return new Uint8Array(buf); });
};
globalThis.Response.prototype.text = function() {
    return this._consumeBytes().then(function(buf) { return __aurora_utf8_decoder__.decode(buf); });
};
globalThis.Response.prototype.json = function() {
    return this.text().then(function(text) { return JSON.parse(text); });
};
globalThis.Response.prototype.blob = function() {
    var type = this.headers.get('content-type') || '';
    return this._consumeBytes().then(function(buf) { return new Blob([buf], { type: type }); });
};
globalThis.Response.prototype.clone = function() {
    var clonedHeaders = new Headers();
    __aurora_copy_headers__(clonedHeaders, this.headers);
    if (this._bytes === null && this._stream) {
        var branches = this._stream.tee();
        this._stream = branches[0];
        return __aurora.__aurora_describe_response__(new Response(branches[1], {
            status: this.status,
            statusText: this.statusText,
            headers: clonedHeaders
        }), this);
    }
    return __aurora.__aurora_describe_response__(new Response(null, {
        status: this.status,
        statusText: this.statusText,
        headers: clonedHeaders,
        _ownedBytes: (this._bytes || new ArrayBuffer(0)).slice(0),
        _hasBody: this._hasBody
    }), this);
};
