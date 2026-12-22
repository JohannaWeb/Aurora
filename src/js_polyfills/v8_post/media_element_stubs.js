    // What media elements do not do natively yet: text tracks, whose cues are
    // ignored, and captureStream(), whose stream is empty.
    (function() {
        var textTracks = new WeakMap();
        function tracksOf(el) {
            if (!(el instanceof HTMLMediaElement)) throw new TypeError('Illegal invocation');
            if (!textTracks.has(el)) textTracks.set(el, []);
            return textTracks.get(el);
        }
        var members = Object.getOwnPropertyDescriptors({
            get textTracks() { return tracksOf(this); },
            addTextTrack(kind, label, lang) {
                var track = {
                    kind: kind || 'subtitles', label: label || '', language: lang || '',
                    mode: 'disabled', cues: [], activeCues: [],
                    addEventListener: function(){}, removeEventListener: function(){},
                    addCue: function(){}, removeCue: function(){}
                };
                tracksOf(this).push(track);
                return track;
            },
            captureStream() {
                return { getTracks: function(){ return []; }, getAudioTracks: function(){ return []; },
                    getVideoTracks: function(){ return []; }, addTrack: function(){}, removeTrack: function(){} };
            }
        });
        Object.defineProperties(HTMLMediaElement.prototype, members);
    })();
