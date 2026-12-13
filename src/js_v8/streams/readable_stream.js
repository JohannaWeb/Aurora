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
