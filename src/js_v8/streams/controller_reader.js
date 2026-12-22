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
                // The standard marks it as handled: a page need not look at it.
                this._closed.promise.catch(function() {});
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
