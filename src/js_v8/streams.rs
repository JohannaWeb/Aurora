//! Web Streams API: `ReadableStream`, `ReadableStreamDefaultReader`, and
//! `ReadableStreamDefaultController` (WHATWG Streams Standard).
//!
//! Installed before the networking bootstrap so `Response.body`,
//! `new Response(stream)`, and `Blob.prototype.stream()` expose real
//! `ReadableStream` instances supporting `getReader()`, `tee()`, `cancel()`,
//! and `for await (... of stream)`.

/// Install `ReadableStream`, `ReadableStreamDefaultReader`, and
/// `ReadableStreamDefaultController` into the current V8 context.
pub(super) fn install(scope: &mut v8::PinScope<'_, '_>) {
    v8::tc_scope!(let scope, scope);
    let source = r#"
        (function() {
            if (typeof globalThis.ReadableStream === 'function') return;

            function makeDeferred() {
                var resolve, reject;
                var promise = new Promise(function(res, rej) {
                    resolve = res;
                    reject = rej;
                });
                return { promise: promise, resolve: resolve, reject: reject };
            }

            function defineToStringTag(proto, name) {
                Object.defineProperty(proto, Symbol.toStringTag, {
                    value: name,
                    configurable: true
                });
            }

            function ReadableStreamDefaultController(stream, underlyingSource, sizeAlgorithm, highWaterMark) {
                this._stream = stream;
                this._source = underlyingSource || {};
                this._sizeAlgorithm = sizeAlgorithm;
                this._highWaterMark = highWaterMark;
                this._queue = [];
                this._queueTotalSize = 0;
                this._started = false;
                this._closeRequested = false;
                this._pullAgain = false;
                this._pulling = false;
            }
            defineToStringTag(ReadableStreamDefaultController.prototype, 'ReadableStreamDefaultController');

            Object.defineProperty(ReadableStreamDefaultController.prototype, 'desiredSize', {
                get: function() {
                    var state = this._stream._state;
                    if (state === 'errored') return null;
                    if (state === 'closed') return 0;
                    return this._highWaterMark - this._queueTotalSize;
                },
                enumerable: true,
                configurable: true
            });

            ReadableStreamDefaultController.prototype._pullIfNeeded = function() {
                var self = this;
                var stream = this._stream;
                if (!this._started || this._closeRequested || stream._state !== 'readable') return;
                var hasReaderRequests = stream._reader && stream._reader._readRequests.length > 0;
                var wantsMore = hasReaderRequests || (this._highWaterMark - this._queueTotalSize > 0);
                if (!wantsMore) return;
                if (this._pulling) {
                    this._pullAgain = true;
                    return;
                }
                if (typeof this._source.pull !== 'function') return;
                this._pulling = true;
                var result;
                try {
                    result = this._source.pull(this);
                } catch (e) {
                    this._pulling = false;
                    this.error(e);
                    return;
                }
                Promise.resolve(result).then(function() {
                    self._pulling = false;
                    if (self._pullAgain) {
                        self._pullAgain = false;
                        self._pullIfNeeded();
                    }
                }, function(e) {
                    self._pulling = false;
                    self.error(e);
                });
            };

            ReadableStreamDefaultController.prototype.enqueue = function(chunk) {
                var stream = this._stream;
                if (this._closeRequested || stream._state !== 'readable') {
                    throw new TypeError('Cannot enqueue into a closed or errored ReadableStream');
                }
                var reader = stream._reader;
                if (reader && reader._readRequests.length > 0) {
                    var req = reader._readRequests.shift();
                    req.resolve({ value: chunk, done: false });
                } else {
                    var size = 1;
                    if (typeof this._sizeAlgorithm === 'function') {
                        try {
                            size = Number(this._sizeAlgorithm(chunk));
                            if (!(size >= 0) || size === Infinity) {
                                throw new RangeError('Invalid chunk size');
                            }
                        } catch (e) {
                            this.error(e);
                            throw e;
                        }
                    }
                    this._queue.push({ value: chunk, size: size });
                    this._queueTotalSize += size;
                }
                this._pullIfNeeded();
            };

            ReadableStreamDefaultController.prototype.close = function() {
                var stream = this._stream;
                if (this._closeRequested || stream._state !== 'readable') {
                    throw new TypeError('Cannot close a closed or errored ReadableStream');
                }
                this._closeRequested = true;
                if (this._queue.length === 0) {
                    stream._finishClose();
                }
            };

            ReadableStreamDefaultController.prototype.error = function(e) {
                var stream = this._stream;
                if (stream._state !== 'readable') return;
                this._queue = [];
                this._queueTotalSize = 0;
                stream._state = 'errored';
                stream._storedError = e;
                var reader = stream._reader;
                if (reader) {
                    var pending = reader._readRequests.splice(0);
                    for (var i = 0; i < pending.length; i++) pending[i].reject(e);
                    reader._closed.reject(e);
                }
            };

            function ReadableStreamDefaultReader(stream) {
                if (!(stream instanceof ReadableStream)) {
                    throw new TypeError('ReadableStreamDefaultReader requires a ReadableStream');
                }
                if (stream._reader !== null) {
                    throw new TypeError('ReadableStream is already locked to a reader');
                }
                this._stream = stream;
                this._readRequests = [];
                this._closed = makeDeferred();
                stream._reader = this;
                if (stream._state === 'closed') {
                    this._closed.resolve(undefined);
                } else if (stream._state === 'errored') {
                    this._closed.reject(stream._storedError);
                }
            }
            defineToStringTag(ReadableStreamDefaultReader.prototype, 'ReadableStreamDefaultReader');

            Object.defineProperty(ReadableStreamDefaultReader.prototype, 'closed', {
                get: function() { return this._closed.promise; },
                enumerable: true,
                configurable: true
            });

            ReadableStreamDefaultReader.prototype.read = function() {
                var stream = this._stream;
                if (!stream) {
                    return Promise.reject(new TypeError('Reader lock has been released'));
                }
                if (stream._state === 'closed') {
                    return Promise.resolve({ value: undefined, done: true });
                }
                if (stream._state === 'errored') {
                    return Promise.reject(stream._storedError);
                }
                var ctrl = stream._controller;
                if (ctrl._queue.length > 0) {
                    var item = ctrl._queue.shift();
                    ctrl._queueTotalSize = Math.max(0, ctrl._queueTotalSize - item.size);
                    if (ctrl._closeRequested && ctrl._queue.length === 0) {
                        stream._finishClose();
                    } else {
                        ctrl._pullIfNeeded();
                    }
                    return Promise.resolve({ value: item.value, done: false });
                }
                var deferred = makeDeferred();
                this._readRequests.push(deferred);
                ctrl._pullIfNeeded();
                return deferred.promise;
            };

            ReadableStreamDefaultReader.prototype.cancel = function(reason) {
                var stream = this._stream;
                if (!stream) {
                    return Promise.reject(new TypeError('Reader lock has been released'));
                }
                return stream._cancelInternal(reason);
            };

            ReadableStreamDefaultReader.prototype.releaseLock = function() {
                var stream = this._stream;
                if (!stream) return;
                if (this._readRequests.length > 0) {
                    throw new TypeError('Cannot release a reader lock while read requests are pending');
                }
                if (stream._state === 'readable') {
                    this._closed.reject(new TypeError('Reader lock was released'));
                    this._closed.promise.catch(function() {});
                } else {
                    this._closed = makeDeferred();
                    this._closed.reject(new TypeError('Reader lock was released'));
                    this._closed.promise.catch(function() {});
                }
                stream._reader = null;
                this._stream = null;
            };

            function ReadableStream(underlyingSource, strategy) {
                underlyingSource = underlyingSource || {};
                strategy = strategy || {};
                var hwm = strategy.highWaterMark !== undefined ? Number(strategy.highWaterMark) : 1;
                if (isNaN(hwm) || hwm < 0) {
                    throw new RangeError('highWaterMark must be a non-negative number');
                }
                this._state = 'readable';
                this._storedError = undefined;
                this._reader = null;
                this._controller = new ReadableStreamDefaultController(
                    this,
                    underlyingSource,
                    strategy.size,
                    hwm
                );
                var ctrl = this._controller;
                var startResult;
                if (typeof underlyingSource.start === 'function') {
                    startResult = underlyingSource.start(ctrl);
                }
                Promise.resolve(startResult).then(function() {
                    ctrl._started = true;
                    ctrl._pullIfNeeded();
                }, function(e) {
                    ctrl.error(e);
                });
            }
            defineToStringTag(ReadableStream.prototype, 'ReadableStream');

            Object.defineProperty(ReadableStream.prototype, 'locked', {
                get: function() { return this._reader !== null; },
                enumerable: true,
                configurable: true
            });

            ReadableStream.prototype._finishClose = function() {
                if (this._state !== 'readable') return;
                this._state = 'closed';
                var reader = this._reader;
                if (reader) {
                    var pending = reader._readRequests.splice(0);
                    for (var i = 0; i < pending.length; i++) {
                        pending[i].resolve({ value: undefined, done: true });
                    }
                    reader._closed.resolve(undefined);
                }
            };

            ReadableStream.prototype._cancelInternal = function(reason) {
                if (this._state === 'closed') return Promise.resolve(undefined);
                if (this._state === 'errored') return Promise.reject(this._storedError);
                var ctrl = this._controller;
                ctrl._queue = [];
                ctrl._queueTotalSize = 0;
                this._finishClose();
                if (typeof ctrl._source.cancel === 'function') {
                    try {
                        return Promise.resolve(ctrl._source.cancel(reason)).then(function() {});
                    } catch (e) {
                        return Promise.reject(e);
                    }
                }
                return Promise.resolve(undefined);
            };

            ReadableStream.prototype.getReader = function() {
                return new ReadableStreamDefaultReader(this);
            };

            ReadableStream.prototype.cancel = function(reason) {
                if (this._reader !== null) {
                    return Promise.reject(new TypeError('Cannot cancel a locked ReadableStream'));
                }
                return this._cancelInternal(reason);
            };

            ReadableStream.prototype.tee = function() {
                var reader = this.getReader();
                var reading = false;
                var closedOrErrored = false;
                var canceled1 = false;
                var canceled2 = false;
                var reason1, reason2;
                var cancelDeferred = makeDeferred();
                var ctrl1, ctrl2;

                function pullAlgorithm() {
                    if (reading) return Promise.resolve(undefined);
                    reading = true;
                    return reader.read().then(function(result) {
                        reading = false;
                        if (result.done) {
                            if (!closedOrErrored) {
                                closedOrErrored = true;
                                if (!canceled1) ctrl1.close();
                                if (!canceled2) ctrl2.close();
                                cancelDeferred.resolve(undefined);
                            }
                            return;
                        }
                        if (!canceled1) ctrl1.enqueue(result.value);
                        if (!canceled2) ctrl2.enqueue(result.value);
                    }, function(e) {
                        reading = false;
                        if (!closedOrErrored) {
                            closedOrErrored = true;
                            if (!canceled1) ctrl1.error(e);
                            if (!canceled2) ctrl2.error(e);
                            cancelDeferred.resolve(undefined);
                        }
                    });
                }

                var branch1 = new ReadableStream({
                    start: function(c) { ctrl1 = c; },
                    pull: pullAlgorithm,
                    cancel: function(reason) {
                        canceled1 = true;
                        reason1 = reason;
                        if (canceled2) {
                            reader.cancel([reason1, reason2]).then(cancelDeferred.resolve, cancelDeferred.reject);
                        }
                        return cancelDeferred.promise;
                    }
                });
                var branch2 = new ReadableStream({
                    start: function(c) { ctrl2 = c; },
                    pull: pullAlgorithm,
                    cancel: function(reason) {
                        canceled2 = true;
                        reason2 = reason;
                        if (canceled1) {
                            reader.cancel([reason1, reason2]).then(cancelDeferred.resolve, cancelDeferred.reject);
                        }
                        return cancelDeferred.promise;
                    }
                });
                return [branch1, branch2];
            };

            ReadableStream.prototype.values = function(options) {
                var preventCancel = Boolean(options && options.preventCancel);
                var reader = this.getReader();
                var finished = false;
                var iter = {
                    next: function() {
                        if (finished) return Promise.resolve({ value: undefined, done: true });
                        return reader.read().then(function(res) {
                            if (res.done) {
                                finished = true;
                                reader.releaseLock();
                            }
                            return res;
                        }, function(e) {
                            finished = true;
                            reader.releaseLock();
                            throw e;
                        });
                    },
                    return: function(value) {
                        if (finished) return Promise.resolve({ value: value, done: true });
                        finished = true;
                        var done = function() {
                            reader.releaseLock();
                            return { value: value, done: true };
                        };
                        if (preventCancel) return Promise.resolve(done());
                        return reader.cancel(value).then(done);
                    }
                };
                iter[Symbol.asyncIterator] = function() { return iter; };
                return iter;
            };
            ReadableStream.prototype[Symbol.asyncIterator] = ReadableStream.prototype.values;

            globalThis.ReadableStreamDefaultController = ReadableStreamDefaultController;
            globalThis.ReadableStreamDefaultReader = ReadableStreamDefaultReader;
            globalThis.ReadableStream = ReadableStream;
        })();
    "#;
    if let Err(e) = super::runtime::compile_and_run(scope, source) {
        log::warn!(target: "aurora::js", "[JS] streams install failed: {e}");
    }
}
