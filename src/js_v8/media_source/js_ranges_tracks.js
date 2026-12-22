var MERGE_EPS = 1e-6;

// Schedule on the window task queue, after the current microtask checkpoint.
var queueTask = globalThis.setTimeout;
function queueEvent(target, name) {
    queueTask(function() { target.dispatchEvent(new Event(name)); }, 0);
}

// Engine-private state of the MSE objects. Chrome's carry no own
// properties, so neither do these: each object's state lives here.
var slots = new WeakMap();
function slot(obj) {
    var state = slots.get(obj);
    if (!state) throw new TypeError('Illegal invocation');
    return state;
}
// An instance of an interface pages cannot construct, with its state.
function make(Ctor, state) {
    var obj = Object.create(Ctor.prototype);
    slots.set(obj, state);
    return obj;
}
function illegalConstructor() {
    throw new TypeError('Illegal constructor');
}
// `on<event>` handler attributes, stored with the object's state
// ([LegacyTreatNonObjectAsNull]).
function defineHandlers(proto, names) {
    names.forEach(function(name) {
        var d = Object.getOwnPropertyDescriptor({
            get [name]() { var v = slot(this)[name]; return v === undefined ? null : v; },
            set [name](v) {
                slot(this)[name] = (typeof v === 'function' || (typeof v === 'object' && v !== null)) ? v : null;
            }
        }, name);
        Object.defineProperty(proto, name, { get: d.get, set: d.set, enumerable: true, configurable: true });
    });
}

// The track lists of a media element. Chrome ships no AudioTrack/VideoTrack
// interfaces (they sit behind a flag), so these stay engine-private.
var elementTracks = new WeakMap();
function mediaTracks(el) {
    if (!elementTracks.has(el)) {
        elementTracks.set(el, { audio: new AudioTrackList(), video: new VideoTrackList() });
    }
    return elementTracks.get(el);
}

function defineToStringTag(proto, name) {
    Object.defineProperty(proto, Symbol.toStringTag, {
        value: name,
        configurable: true
    });
}

function normalizeRanges(ranges) {
    if (!ranges || !ranges.length) return [];
    var copy = [];
    for (var i = 0; i < ranges.length; i++) {
        var r = ranges[i];
        if (r && r.length >= 2 && isFinite(r[0]) && isFinite(r[1]) && r[1] >= r[0]) {
            copy.push([Number(r[0]), Number(r[1])]);
        }
    }
    if (!copy.length) return [];
    copy.sort(function(a, b) { return a[0] - b[0] || a[1] - b[1]; });
    var merged = [copy[0]];
    for (var j = 1; j < copy.length; j++) {
        var prev = merged[merged.length - 1];
        var cur = copy[j];
        if (cur[0] <= prev[1] + MERGE_EPS) {
            if (cur[1] > prev[1]) prev[1] = cur[1];
        } else {
            merged.push(cur);
        }
    }
    return merged;
}

function intersectRanges(a, b) {
    var out = [];
    var i = 0, j = 0;
    while (i < a.length && j < b.length) {
        var s = Math.max(a[i][0], b[j][0]);
        var e = Math.min(a[i][1], b[j][1]);
        if (e > s) out.push([s, e]);
        if (a[i][1] < b[j][1]) i++;
        else j++;
    }
    return out;
}

// ---------------------------------------------------------------
// TimeRanges
// ---------------------------------------------------------------
function TimeRanges() {
    illegalConstructor();
}
function makeTimeRanges(ranges) {
    return make(TimeRanges, { ranges: normalizeRanges(ranges) });
}
defineToStringTag(TimeRanges.prototype, 'TimeRanges');
Object.defineProperty(TimeRanges.prototype, 'length', {
    get: function() { return slot(this).ranges.length; },
    enumerable: true,
    configurable: true
});
TimeRanges.prototype.start = function(index) {
    var i = Number(index);
    if (!isFinite(i) || i < 0 || Math.floor(i) >= slot(this).ranges.length) {
        throw new DOMException('Failed to execute \'start\' on \'TimeRanges\': The index provided (' + index + ') is out of range.', 'IndexSizeError');
    }
    return slot(this).ranges[Math.floor(i)][0];
};
TimeRanges.prototype.end = function(index) {
    var i = Number(index);
    if (!isFinite(i) || i < 0 || Math.floor(i) >= slot(this).ranges.length) {
        throw new DOMException('Failed to execute \'end\' on \'TimeRanges\': The index provided (' + index + ') is out of range.', 'IndexSizeError');
    }
    return slot(this).ranges[Math.floor(i)][1];
};

// ---------------------------------------------------------------
// SourceBufferList
// ---------------------------------------------------------------
function SourceBufferList() {
    illegalConstructor();
}
function makeSourceBufferList() {
    return make(SourceBufferList, { items: [] });
}
SourceBufferList.prototype = Object.create(EventTarget.prototype);
SourceBufferList.prototype.constructor = SourceBufferList;
defineToStringTag(SourceBufferList.prototype, 'SourceBufferList');
defineHandlers(SourceBufferList.prototype, ['onaddsourcebuffer', 'onremovesourcebuffer']);
Object.defineProperty(SourceBufferList.prototype, 'length', {
    get: function() { return slot(this).items.length; },
    enumerable: true,
    configurable: true
});
// Mirror a list's items as its indexed properties.
function syncIndices(list, prevLen) {
    var len = slot(list).items.length;
    for (var i = 0; i < len; i++) {
        list[i] = slot(list).items[i];
    }
    for (var j = len; j < prevLen; j++) {
        delete list[j];
    }
}
function listAdd(list, sb) {
    var prev = slot(list).items.length;
    slot(list).items.push(sb);
    // Both lists follow SourceBuffer creation order, including late activation.
    slot(list).items.sort(function(a, b) { return slot(a).id - slot(b).id; });
    syncIndices(list, prev);
    queueEvent(list, 'addsourcebuffer');
}
function listRemove(list, sb) {
    var idx = slot(list).items.indexOf(sb);
    if (idx < 0) return false;
    var prev = slot(list).items.length;
    slot(list).items.splice(idx, 1);
    syncIndices(list, prev);
    queueEvent(list, 'removesourcebuffer');
    return true;
}
function listClear(list) {
    var prev = slot(list).items.length;
    slot(list).items.length = 0;
    syncIndices(list, prev);
    if (prev) queueEvent(list, 'removesourcebuffer');
}
SourceBufferList.prototype[Symbol.iterator] = function() {
    var items = slot(this).items.slice();
    var idx = 0;
    return {
        next: function() {
            if (idx < items.length) return { value: items[idx++], done: false };
            return { value: undefined, done: true };
        }
    };
};

// ---------------------------------------------------------------
// TrackEvent, AudioTrack, VideoTrack, AudioTrackList, VideoTrackList
// ---------------------------------------------------------------
function TrackEvent(type, init) {
    var ev = new Event(type, init);
    ev.track = (init && init.track !== undefined) ? init.track : null;
    Object.setPrototypeOf(ev, TrackEvent.prototype);
    return ev;
}
TrackEvent.prototype = Object.create(Event.prototype);
TrackEvent.prototype.constructor = TrackEvent;
defineToStringTag(TrackEvent.prototype, 'TrackEvent');

function queueTrackEvent(target, name, track) {
    queueTask(function() {
        var ev = new TrackEvent(name, { track: track });
        target.dispatchEvent(ev);
    }, 0);
}

function AudioTrack(id, kind, label, language, sourceBuffer) {
    this.id = String(id);
    this.kind = kind || 'main';
    this.label = label || '';
    this.language = language || '';
    this.sourceBuffer = sourceBuffer || null;
    slots.set(this, { enabled: false, mediaTrackList: null });
}
defineToStringTag(AudioTrack.prototype, 'AudioTrack');
Object.defineProperty(AudioTrack.prototype, 'enabled', {
    get: function() { return slot(this).enabled; },
    set: function(v) {
        var next = !!v;
        if (next === slot(this).enabled) return;
        slot(this).enabled = next;
        if (slot(this).mediaTrackList) {
            queueEvent(slot(this).mediaTrackList, 'change');
        }
        if (this.sourceBuffer && slot(this.sourceBuffer).audioTracks) {
            queueEvent(slot(this.sourceBuffer).audioTracks, 'change');
        }
        if (this.sourceBuffer && slot(this.sourceBuffer).mediaSource) {
            syncActiveSourceBuffers(slot(this.sourceBuffer).mediaSource);
        }
    },
    enumerable: true,
    configurable: true
});

function VideoTrack(id, kind, label, language, sourceBuffer) {
    this.id = String(id);
    this.kind = kind || 'main';
    this.label = label || '';
    this.language = language || '';
    this.sourceBuffer = sourceBuffer || null;
    slots.set(this, { selected: false, mediaTrackList: null });
}
defineToStringTag(VideoTrack.prototype, 'VideoTrack');
Object.defineProperty(VideoTrack.prototype, 'selected', {
    get: function() { return slot(this).selected; },
    set: function(v) {
        var next = !!v;
        if (next === slot(this).selected) return;
        if (next && slot(this).mediaTrackList) {
            var list = slot(slot(this).mediaTrackList).items;
            for (var i = 0; i < list.length; i++) {
                if (list[i] !== this && slot(list[i]).selected) {
                    slot(list[i]).selected = false;
                }
            }
        }
        slot(this).selected = next;
        if (slot(this).mediaTrackList) {
            queueEvent(slot(this).mediaTrackList, 'change');
        }
        if (this.sourceBuffer && slot(this.sourceBuffer).videoTracks) {
            queueEvent(slot(this.sourceBuffer).videoTracks, 'change');
        }
        if (this.sourceBuffer && slot(this.sourceBuffer).mediaSource) {
            syncActiveSourceBuffers(slot(this.sourceBuffer).mediaSource);
        }
    },
    enumerable: true,
    configurable: true
});

function installTrackListProto(Ctor, tag, isVideo) {
    Ctor.prototype = Object.create(EventTarget.prototype);
    Ctor.prototype.constructor = Ctor;
    defineToStringTag(Ctor.prototype, tag);
    Object.defineProperty(Ctor.prototype, 'length', {
        get: function() { return slot(this).items.length; },
        enumerable: true,
        configurable: true
    });
    if (isVideo) {
        Object.defineProperty(Ctor.prototype, 'selectedIndex', {
            get: function() {
                for (var i = 0; i < slot(this).items.length; i++) {
                    if (slot(slot(this).items[i]).selected) return i;
                }
                return -1;
            },
            enumerable: true,
            configurable: true
        });
    }
    Ctor.prototype.getTrackById = function(id) {
        var key = String(id);
        for (var i = 0; i < slot(this).items.length; i++) {
            if (slot(this).items[i].id === key) return slot(this).items[i];
        }
        return null;
    };
    Ctor.prototype[Symbol.iterator] = function() {
        var items = slot(this).items.slice();
        var idx = 0;
        return {
            next: function() {
                if (idx < items.length) return { value: items[idx++], done: false };
                return { value: undefined, done: true };
            }
        };
    };
}
function addTrack(list, track) {
    var prev = slot(list).items.length;
    slot(list).items.push(track);
    syncIndices(list, prev);
    queueTrackEvent(list, 'addtrack', track);
}
function removeTrack(list, track) {
    var idx = slot(list).items.indexOf(track);
    if (idx < 0) return false;
    var prev = slot(list).items.length;
    slot(list).items.splice(idx, 1);
    syncIndices(list, prev);
    queueTrackEvent(list, 'removetrack', track);
    return true;
}

function AudioTrackList() {
    slots.set(this, { items: [] });
    this.onchange = null;
    this.onaddtrack = null;
    this.onremovetrack = null;
}
installTrackListProto(AudioTrackList, 'AudioTrackList', false);

function VideoTrackList() {
    slots.set(this, { items: [] });
    this.onchange = null;
    this.onaddtrack = null;
    this.onremovetrack = null;
}
installTrackListProto(VideoTrackList, 'VideoTrackList', true);
