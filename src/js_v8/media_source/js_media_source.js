// ---------------------------------------------------------------
// MediaSource
// ---------------------------------------------------------------
function MediaSource() {
    if (!new.target) {
        throw new TypeError('Failed to construct \'MediaSource\': Please use the \'new\' operator, this DOM object constructor cannot be called as a function.');
    }
    slots.set(this, {
        readyState: 'closed',
        duration: NaN,
        mediaElement: null,
        liveSeekableRange: null,
        sourceBuffers: makeSourceBufferList(),
        activeSourceBuffers: makeSourceBufferList()
    });
}
MediaSource.prototype = Object.create(EventTarget.prototype);
MediaSource.prototype.constructor = MediaSource;
defineToStringTag(MediaSource.prototype, 'MediaSource');
defineHandlers(MediaSource.prototype, ['onsourceopen', 'onsourceended', 'onsourceclose']);
['sourceBuffers', 'activeSourceBuffers'].forEach(function(name) {
    var get = Object.getOwnPropertyDescriptor({ get [name]() { return slot(this)[name]; } }, name).get;
    Object.defineProperty(MediaSource.prototype, name, { get: get, enumerable: true, configurable: true });
});

MediaSource.isTypeSupported = function(type) {
    if (!arguments.length) throw new TypeError('isTypeSupported requires a type');
    return !!__aurora.__aurora_mse_is_type_supported__(String(type));
};
MediaSource.canConstructInDedicatedWorker = false;

Object.defineProperty(MediaSource.prototype, 'readyState', {
    get: function() { return slot(this).readyState; },
    enumerable: true,
    configurable: true
});
Object.defineProperty(MediaSource.prototype, 'duration', {
    get: function() {
        return slot(this).readyState === 'closed' ? NaN : slot(this).duration;
    },
    set: function(v) {
        var n = Number(v);
        if (isNaN(n) || n < 0) {
            throw new TypeError('Failed to set \'duration\' on \'MediaSource\': The duration provided is invalid.');
        }
        if (slot(this).readyState !== 'open') {
            throw new DOMException('Failed to set \'duration\' on \'MediaSource\': The MediaSource\'s readyState is not \'open\'.', 'InvalidStateError');
        }
        var items = slot(slot(this).sourceBuffers).items;
        for (var i = 0; i < items.length; i++) {
            if (slot(items[i]).updating) {
                throw new DOMException('Failed to set \'duration\' on \'MediaSource\': Updating is true on one or more SourceBuffers.', 'InvalidStateError');
            }
        }
        // W3C MSE §2.4.6 Duration Change Algorithm
        if (slot(this).mediaElement) {
            var bounds = __aurora.__aurora_mse_highest_buffered__(slot(this).mediaElement);
            if (bounds && bounds.length >= 2) {
                var highestStart = bounds[0];
                var highestEnd = bounds[1];
                if (n < highestStart - 1e-6) {
                    throw new DOMException('Failed to set \'duration\' on \'MediaSource\': Setting duration below highest presentation timestamp of any buffered coded frames is disallowed.', 'InvalidStateError');
                }
                if (n < highestEnd) {
                    n = highestEnd;
                }
            }
        }
        slot(this).duration = n;
        notifyElementUpdate(this, false);
        if (slot(this).mediaElement && isFinite(n) && slot(this).mediaElement.currentTime > n) {
            slot(this).mediaElement.currentTime = n;
        }
    },
    enumerable: true,
    configurable: true
});

function reopen(ms) {
    if (slot(ms).readyState !== 'ended') return;
    slot(ms).readyState = 'open';
    if (slot(ms).mediaElement) {
        __aurora.__aurora_media_control__(slot(ms).mediaElement, 'ended', false);
    }
    queueEvent(ms, 'sourceopen');
}

MediaSource.prototype.addSourceBuffer = function(type) {
    var mime = arguments.length ? String(type) : '';
    if (!mime) {
        throw new TypeError('Failed to execute \'addSourceBuffer\' on \'MediaSource\': The type provided is empty.');
    }
    if (!MediaSource.isTypeSupported(mime)) {
        throw new DOMException('Failed to execute \'addSourceBuffer\' on \'MediaSource\': The type provided (\'' + mime + '\') is unsupported.', 'NotSupportedError');
    }
    if (slot(this).readyState !== 'open') {
        throw new DOMException('Failed to execute \'addSourceBuffer\' on \'MediaSource\': The MediaSource\'s readyState is not \'open\'.', 'InvalidStateError');
    }
    var sb = makeSourceBuffer(this, mime);
    if (slot(this).mediaElement) {
        var ok = __aurora.__aurora_mse_sb_add__(slot(this).mediaElement, slot(sb).id, mime);
        if (!ok) {
            throw new DOMException('Failed to execute \'addSourceBuffer\' on \'MediaSource\': The type provided (\'' + mime + '\') is unsupported.', 'NotSupportedError');
        }
    }
    listAdd(slot(this).sourceBuffers, sb);
    return sb;
};

function removeAllTracks(sb, el) {
    var elT = el ? mediaTracks(el) : null;
    var removedEnabledAudio = false;
    var removedSelectedVideo = false;
    var aItems = slot(slot(sb).audioTracks).items.slice();
    for (var i = 0; i < aItems.length; i++) {
        var at = aItems[i];
        if (slot(at).enabled) removedEnabledAudio = true;
        slot(at).enabled = false;
        at.sourceBuffer = null;
        slot(at).mediaTrackList = null;
        removeTrack(slot(sb).audioTracks, at);
        if (elT) removeTrack(elT.audio, at);
    }
    var vItems = slot(slot(sb).videoTracks).items.slice();
    for (var j = 0; j < vItems.length; j++) {
        var vt = vItems[j];
        if (slot(vt).selected) removedSelectedVideo = true;
        slot(vt).selected = false;
        vt.sourceBuffer = null;
        slot(vt).mediaTrackList = null;
        removeTrack(slot(sb).videoTracks, vt);
        if (elT) removeTrack(elT.video, vt);
    }
    if (removedEnabledAudio && elT) {
        queueEvent(elT.audio, 'change');
    }
    if (removedSelectedVideo && elT) {
        queueEvent(elT.video, 'change');
    }
}

function hasActiveTrack(sb) {
    for (var i = 0; i < slot(slot(sb).audioTracks).items.length; i++) {
        if (slot(slot(slot(sb).audioTracks).items[i]).enabled) return true;
    }
    for (var j = 0; j < slot(slot(sb).videoTracks).items.length; j++) {
        if (slot(slot(slot(sb).videoTracks).items[j]).selected) return true;
    }
    return false;
}

function syncActiveSourceBuffers(ms) {
    var all = slot(slot(ms).sourceBuffers).items;
    for (var i = 0; i < all.length; i++) {
        var sb = all[i];
        var shouldBeActive = slot(sb).hasInit && hasActiveTrack(sb);
        var isActive = slot(slot(ms).activeSourceBuffers).items.indexOf(sb) >= 0;
        if (shouldBeActive && !isActive) {
            listAdd(slot(ms).activeSourceBuffers, sb);
        } else if (!shouldBeActive && isActive) {
            listRemove(slot(ms).activeSourceBuffers, sb);
        }
    }
}

MediaSource.prototype.removeSourceBuffer = function(sb) {
    if (!(sb instanceof SourceBuffer)) {
        throw new TypeError('Failed to execute \'removeSourceBuffer\' on \'MediaSource\': parameter 1 is not of type \'SourceBuffer\'.');
    }
    if (slot(slot(this).sourceBuffers).items.indexOf(sb) < 0) {
        throw new DOMException('Failed to execute \'removeSourceBuffer\' on \'MediaSource\': The SourceBuffer provided is not contained in this MediaSource.', 'NotFoundError');
    }
    if (slot(sb).updating) {
        if (slot(sb).pendingOp) slot(sb).pendingOp.aborted = true;
        slot(sb).pendingOp = null;
        slot(sb).updating = false;
        queueEvent(sb, 'abort');
        queueEvent(sb, 'updateend');
    }
    removeAllTracks(sb, slot(this).mediaElement);
    if (slot(this).mediaElement) {
        __aurora.__aurora_mse_sb_remove__(slot(this).mediaElement, slot(sb).id);
    }
    slot(sb).mediaSource = null;
    listRemove(slot(this).activeSourceBuffers, sb);
    listRemove(slot(this).sourceBuffers, sb);
};

MediaSource.prototype.endOfStream = function(error) {
    if (error !== undefined && error !== 'network' && error !== 'decode') {
        throw new TypeError('Failed to execute \'endOfStream\' on \'MediaSource\': Invalid error value.');
    }
    if (slot(this).readyState !== 'open') {
        throw new DOMException('Failed to execute \'endOfStream\' on \'MediaSource\': The MediaSource\'s readyState is not \'open\'.', 'InvalidStateError');
    }
    var items = slot(slot(this).sourceBuffers).items;
    for (var i = 0; i < items.length; i++) {
        if (slot(items[i]).updating) {
            throw new DOMException('Failed to execute \'endOfStream\' on \'MediaSource\': Updating is true on one or more SourceBuffers.', 'InvalidStateError');
        }
    }
    slot(this).readyState = 'ended';
    if (slot(this).mediaElement) {
        __aurora.__aurora_media_control__(slot(this).mediaElement, 'ended', true);
    }
    queueEvent(this, 'sourceended');
    if (!error) {
        slot(this).duration = highestBufferedEnd(items);
        notifyElementUpdate(this, false);
    } else {
        // W3C MSE §2.4.7 End of Stream Algorithm (network / decode error)
        var el = slot(this).mediaElement;
        if (el) __aurora.__aurora_mse_error__(el, error);
    }
};

MediaSource.prototype.setLiveSeekableRange = function(start, end) {
    if (slot(this).readyState !== 'open') {
        throw new DOMException('Failed to execute \'setLiveSeekableRange\' on \'MediaSource\': The MediaSource\'s readyState is not \'open\'.', 'InvalidStateError');
    }
    var s = Number(start);
    var e = Number(end);
    if (!isFinite(s) || !isFinite(e) || s < 0 || s > e) {
        throw new TypeError('Invalid live seekable range');
    }
    slot(this).liveSeekableRange = [s, e];
};

MediaSource.prototype.clearLiveSeekableRange = function() {
    if (slot(this).readyState !== 'open') {
        throw new DOMException('Failed to execute \'clearLiveSeekableRange\' on \'MediaSource\': The MediaSource\'s readyState is not \'open\'.', 'InvalidStateError');
    }
    slot(this).liveSeekableRange = null;
};

function highestBufferedEnd(buffers) {
    var end = 0;
    for (var i = 0; i < buffers.length; i++) {
        var ranges = bufferedRanges(buffers[i]);
        if (ranges.length) end = Math.max(end, ranges[ranges.length - 1][1]);
    }
    return end;
}

function computeBuffered(ms) {
    var active = slot(slot(ms).activeSourceBuffers).items;
    var end = highestBufferedEnd(active);
    if (!end) return makeTimeRanges([]);
    var acc = [[0, end]];
    for (var i = 0; i < active.length && acc.length; i++) {
        var ranges = bufferedRanges(active[i]);
        if (slot(ms).readyState === 'ended' && ranges.length) {
            ranges = ranges.slice();
            var last = ranges.length - 1;
            ranges[last] = [ranges[last][0], end];
        }
        acc = intersectRanges(acc, ranges);
    }
    return makeTimeRanges(acc);
}

function notifyElementUpdate(ms, initReceived) {
    var el = slot(ms).mediaElement;
    if (el && typeof __aurora.__aurora_media_control__ === 'function') {
        if (slot(ms).duration >= 0) {
            __aurora.__aurora_media_control__(el, 'duration', slot(ms).duration);
        }
        __aurora.__aurora_media_control__(el, 'ended', slot(ms).readyState === 'ended');
    }
    if (!el || !__aurora.__aurora_is_media_element__(el)) return;
    var items = slot(slot(ms).activeSourceBuffers).items;
    var anyInit = !!initReceived;
    var anyBuffered = false;
    for (var i = 0; i < items.length; i++) {
        if (slot(items[i]).hasInit) anyInit = true;
        if (bufferedRanges(items[i]).length > 0) anyBuffered = true;
    }
    __aurora.__aurora_mse_update__(el, {
        duration: slot(ms).duration,
        hasInit: anyInit,
        hasBuffered: anyBuffered,
        ended: slot(ms).readyState === 'ended'
    });
}

function attachToElement(ms, el) {
    if (slot(ms).readyState !== 'closed' || slot(ms).mediaElement) return false;
    slot(ms).mediaElement = el;
    slot(ms).readyState = 'open';
    var ev = new Event('sourceopen');
    ms.dispatchEvent(ev);
    return true;
}

function detach(ms) {
    var prevEl = slot(ms).mediaElement;
    var items = slot(slot(ms).sourceBuffers).items.slice();
    for (var i = 0; i < items.length; i++) {
        if (slot(items[i]).pendingOp) slot(items[i]).pendingOp.aborted = true;
        slot(items[i]).pendingOp = null;
        slot(items[i]).updating = false;
        removeAllTracks(items[i], prevEl);
        slot(items[i]).mediaSource = null;
    }
    listClear(slot(ms).activeSourceBuffers);
    listClear(slot(ms).sourceBuffers);
    slot(ms).mediaElement = null;
    slot(ms).duration = NaN;
    slot(ms).liveSeekableRange = null;
    if (prevEl && typeof __aurora.__aurora_media_control__ === 'function') {
        __aurora.__aurora_media_control__(prevEl, 'detach', 0);
    }
    if (slot(ms).readyState !== 'closed') {
        slot(ms).readyState = 'closed';
        queueEvent(ms, 'sourceclose');
    }
}

// What media elements need from their attached MediaSource.
__aurora.__aurora_mse__ = {
    timeRanges: makeTimeRanges,
    attach: function(ms, el) { return attachToElement(ms, el); },
    detach: function(ms) { detach(ms); },
    buffered: function(ms) { return computeBuffered(ms); },
    liveSeekableRange: function(ms) { return slot(ms).liveSeekableRange; }
};
globalThis.TimeRanges = TimeRanges;
globalThis.TrackEvent = TrackEvent;
// Chrome ships no AudioTrack/VideoTrack interfaces (they sit behind a
// flag), so the lists stay engine-private: media elements get theirs here.
__aurora.__aurora_new_media_tracks__ = function() {
    return { audio: new AudioTrackList(), video: new VideoTrackList() };
};
globalThis.SourceBufferList = SourceBufferList;
globalThis.SourceBuffer = SourceBuffer;
globalThis.MediaSource = MediaSource;

// ---------------------------------------------------------------
// Object URL registry (Blob + MediaSource)
// ---------------------------------------------------------------
var objectUrls = new Map();
var nextObjectUrlId = 1;

function createObjectURL(obj) {
    var isMediaSource = obj instanceof MediaSource;
    var isBlob = typeof Blob === 'function' && obj instanceof Blob;
    if (!isMediaSource && !isBlob) {
        throw new TypeError('Failed to execute \'createObjectURL\' on \'URL\': Overload resolution failed.');
    }
    var url = 'blob:aurora/' + (nextObjectUrlId++);
    objectUrls.set(url, obj);
    return url;
}

function revokeObjectURL(url) {
    objectUrls.delete(String(url));
}

if (typeof globalThis.URL === 'function') {
    globalThis.URL.createObjectURL = createObjectURL;
    globalThis.URL.revokeObjectURL = revokeObjectURL;
}
__aurora.__aurora_resolve_object_url__ = function(url) {
    var key = String(url || '');
    return objectUrls.has(key) ? objectUrls.get(key) : null;
};

__aurora.__aurora_iframe_blob_html__ = function(url) {
    var blob = objectUrls.get(url);
    if (!(blob instanceof Blob) || !/^text\/html(?:$|;)/i.test(blob.type)) return null;
    var bytes = blob._bytes;
    if (!(bytes instanceof Uint8Array) || bytes.byteLength > 8 * 1024 * 1024) return null;
    return new TextDecoder().decode(bytes);
};
