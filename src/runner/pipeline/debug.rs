use std::env;

pub(super) fn log_youtube_debug_state(runtime: &mut dyn crate::js_engine::JsRuntime, label: &str) {
    if !matches!(
        env::var("AURORA_DEBUG_YOUTUBE").as_deref(),
        Ok("1") | Ok("true") | Ok("TRUE") | Ok("yes") | Ok("YES")
    ) {
        return;
    }

    let _ = runtime.execute(&format!(
        r#"
        (function() {{
            function bool(v) {{ return v ? 'yes' : 'no'; }}
            function count(n) {{ return n && n.childNodes ? n.childNodes.length : 'n/a'; }}
            function keys(o) {{
                try {{ return o ? Object.keys(o).slice(0, 12).join(',') : ''; }}
                catch (e) {{ return 'err:' + e; }}
            }}
            function nodeState(selector) {{
                var el = document.querySelector(selector);
                if (!el) return selector + '=missing';
                return selector +
                    '=exists upgraded=' + bool(el.__ce_upgraded__) +
                    ' connected=' + bool(el.__ce_connected__) +
                    ' connectFailed=' + bool(el.__ce_connect_failed__) +
                    ' children=' + count(el) +
                    ' shadowChildren=' + count(el.shadowRoot) +
                    ' dataKeys=' + keys(el.data || el.__data || el.__dataHost || null);
            }}
            var pr = globalThis.ytInitialPlayerResponse;
            var ytcfgType = typeof globalThis.ytcfg;
            console.log('[yt-probe] {label} ytInitialPlayerResponse=' + bool(pr) +
                ' type=' + typeof pr +
                ' videoDetails=' + bool(pr && pr.videoDetails) +
                ' playability=' + (pr && pr.playabilityStatus ? pr.playabilityStatus.status : 'n/a') +
                ' keys=' + keys(pr));
            console.log('[yt-probe] {label} ytcfg=' + ytcfgType +
                ' app=' + nodeState('ytd-app'));
            console.log('[yt-probe] {label} flexy=' + nodeState('ytd-watch-flexy'));
            var app = document.querySelector('ytd-app');
            var appController = app && (app.polymerController || app);
            var pageManager = appController && appController.$ && appController.$['page-manager'];
            var pageController = pageManager && pageManager.polymerController;
            console.log('[yt-probe] {label} page-manager=' + bool(pageManager) +
                ' lazy=' + (pageManager ? typeof pageManager.lazyPrepareCriticalPages : 'missing') +
                ' controller=' + bool(pageController) +
                ' controllerLazy=' + (pageController ? typeof pageController.lazyPrepareCriticalPages : 'missing') +
                ' own=' + keys(pageManager) +
                ' controllerOwn=' + keys(pageController));
            console.log('[yt-probe] {label} stamped player=' +
                bool(document.querySelector('ytd-player,#movie_player,ytw-player-with-controls')) +
                ' metadata=' + bool(document.querySelector('ytd-watch-metadata')) +
                ' primary=' + bool(document.querySelector('#primary,ytd-watch-grid')) +
                ' secondary=' + bool(document.querySelector('ytd-watch-next-secondary-results-renderer,#secondary')) +
                ' comments=' + bool(document.querySelector('ytd-comments,ytd-comments-entry-point-header-renderer')));
        }})();
        "#
    ));
}
