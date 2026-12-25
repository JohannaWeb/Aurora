use super::blank_dom;
use crate::html::Parser;
use crate::js_v8::V8Runtime;

#[test]
fn v8_defers_stamped_child_upgrade_until_polymer_finishes_indexing() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const events = [];
            function StampChild() {
                events.push('child-ctor');
                HTMLElement.call(this);
            }
            StampChild.prototype = Object.create(HTMLElement.prototype);
            StampChild.prototype.constructor = StampChild;
            StampChild.prototype.ready = function() {
                events.push('child-ready');
            };
            StampChild.prototype.connectedCallback = function() {
                globalThis.stampChildConnected = this.isConnected;
            };

            function StampHost() { HTMLElement.call(this); }
            StampHost.prototype = Object.create(HTMLElement.prototype);
            StampHost.prototype.constructor = StampHost;
            StampHost.prototype._stampTemplate = function(template) {
                const fragment = document.importNode(template.content, true);
                events.length = 0;
                events.push('stamp-start');
                const child = fragment.childNodes[0];
                events.push('during:' + !!child.__ce_upgraded__);
                events.push('stamp-end');
                return fragment;
            };
            StampHost.prototype.ready = function() {
                const template = document.createElement('template');
                template.innerHTML = '<x-stamp-child></x-stamp-child>';
                const fragment = this._stampTemplate(template);
                events.push('after:' + !!fragment.firstChild.__ce_upgraded__);
                const child = fragment.firstChild;
                this.appendChild(fragment);
                events.push('parent:' + (this.firstChild === child));
            };

            customElements.define('x-stamp-child', StampChild);
            customElements.define('x-stamp-host', StampHost);
            document.body.appendChild(document.createElement('x-stamp-host'));
            return events.join('|');
            })()
            "#
        ),
        Ok(
            "stamp-start|during:false|stamp-end|child-ctor|after:true|child-ready|parent:true"
                .to_string()
        )
    );
    assert_eq!(
        runtime.eval_to_string("String(globalThis.stampChildConnected)"),
        Ok("true".to_string())
    );
}

#[test]
fn v8_restores_consumed_template_content_when_cached_metadata_is_reused() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
                function ReusedTemplateHost() { HTMLElement.call(this); }
                ReusedTemplateHost.prototype = Object.create(HTMLElement.prototype);
                ReusedTemplateHost.prototype.constructor = ReusedTemplateHost;
                ReusedTemplateHost.prototype._stampTemplate = function(template) {
                    return document.importNode(template.content, true);
                };
                ReusedTemplateHost.prototype.ready = function() {
                    const template = document.createElement('template');
                    template.innerHTML = '<yt-button-shape></yt-button-shape><tp-yt-paper-tooltip><slot></slot></tp-yt-paper-tooltip>';
                    template._templateInfo = { nodeInfoList: [{}, {}, {}] };
                    this._stampTemplate(template);
                    while (template.content.firstChild) {
                        template.content.removeChild(template.content.firstChild);
                    }
                    const second = this._stampTemplate(template);
                    this.result = second.childNodes.length + '|' + second.childNodes[0].localName + '|' +
                        second.childNodes[1].localName + '|' + second.childNodes[1].firstChild.localName;
                };
                customElements.define('x-reused-template-host', ReusedTemplateHost);
                const host = document.createElement('x-reused-template-host');
                document.body.appendChild(host);
                return host.result;
            })()
            "#
        ),
        Ok("2|yt-button-shape|tp-yt-paper-tooltip|slot".to_string())
    );
}

#[test]
fn v8_defers_controller_stamped_child_upgrade_until_indexing_finishes() {
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            const events = [];
            function ControllerStampChild() {
                events.push('child-ctor');
                HTMLElement.call(this);
            }
            ControllerStampChild.prototype = Object.create(HTMLElement.prototype);
            ControllerStampChild.prototype.constructor = ControllerStampChild;
            ControllerStampChild.prototype.ready = function() {
                events.push('child-ready');
            };

            function ControllerStampHost() { HTMLElement.call(this); }
            ControllerStampHost.prototype = Object.create(HTMLElement.prototype);
            ControllerStampHost.prototype.constructor = ControllerStampHost;
            // Aurora sees this shell method, but YouTube delegates ready() to
            // a raw controller on `inst`. Its public polymerController proxy
            // intentionally does not expose private methods like _stampTemplate.
            ControllerStampHost.prototype._stampTemplate = function() {
                throw new Error('shell stamp should not run');
            };
            ControllerStampHost.prototype.created = function() {
                const host = this;
                this.inst = {
                    hostElement: host,
                    _stampTemplate(template) {
                        const fragment = document.importNode(template.content, true);
                        events.length = 0;
                        events.push('stamp-start');
                        const child = fragment.childNodes[0];
                        events.push('during:' + !!child.__ce_upgraded__);
                        events.push('stamp-end');
                        return fragment;
                    },
                    ready() {
                        const template = document.createElement('template');
                        template.innerHTML = '<x-controller-stamp-child></x-controller-stamp-child>';
                        const fragment = this._stampTemplate(template);
                        events.push('after:' + !!fragment.firstChild.__ce_upgraded__);
                        this.hostElement.appendChild(fragment);
                    },
                };
                this.polymerController = {
                    ready() { host.inst.ready(); },
                };
            };
            ControllerStampHost.prototype.ready = function() {
                this.polymerController.ready();
            };

            customElements.define('x-controller-stamp-child', ControllerStampChild);
            customElements.define('x-controller-stamp-host', ControllerStampHost);
            document.body.appendChild(document.createElement('x-controller-stamp-host'));
            return events.join('|');
            })()
            "#
        ),
        Ok(
            "stamp-start|during:false|stamp-end|child-ctor|after:true|child-ready"
                .to_string()
        )
    );
}

#[test]
fn v8_polymer_id_map_exposes_direct_and_camel_aliases_before_ready() {
    // YouTube/Polymer templates expose stamped ids both through `this.$` and as
    // direct host properties before `ready()` runs. `ytd-watch-flexy.ready()`
    // relies on `this.primary`/`this.secondary`; dashed ids are commonly read as
    // camelCase properties such as `this.playerContainer`.
    let mut runtime = V8Runtime::new(blank_dom());

    assert_eq!(
        runtime.eval_to_string(
            r#"
            (() => {
            function TestPolymerIdMap() {
                HTMLElement.call(this);
                const root = this.attachShadow({ mode: 'open' });
                const primary = document.createElement('div');
                primary.id = 'primary';
                const player = document.createElement('div');
                player.id = 'player-container';
                root.appendChild(primary);
                root.appendChild(player);
            }
            TestPolymerIdMap.prototype = Object.create(HTMLElement.prototype);
            TestPolymerIdMap.prototype.constructor = TestPolymerIdMap;
            TestPolymerIdMap.prototype.ready = function() {
                globalThis.idMapProbe = [
                    this.$ && this.$.primary === this.primary,
                    this.primary && this.primary.id,
                    this.$ && this.$['player-container'] === this.playerContainer,
                    this.playerContainer && this.playerContainer.id
                ].join('|');
            };
            customElements.define('test-polymer-id-map', TestPolymerIdMap);
            document.body.append(document.createElement('test-polymer-id-map'));
            const tpl = document.createElement('template');
            tpl.innerHTML = '<div id="secondary"></div><div id="player-container"></div>';
            function TestLazyIdMap() { HTMLElement.call(this); }
            TestLazyIdMap.template = tpl;
            TestLazyIdMap.prototype = Object.create(HTMLElement.prototype);
            TestLazyIdMap.prototype.constructor = TestLazyIdMap;
            TestLazyIdMap.prototype.ready = function() {
                const t = this.constructor.template;
                const root = this.attachShadow({ mode: 'open' });
                root.appendChild(t.content.cloneNode(true));
                globalThis.lazyIdMapProbe = [
                    this.secondary && this.secondary.id,
                    this.playerContainer && this.playerContainer.id,
                    typeof this.secondary.addEventListener
                ].join('|');
            };
            customElements.define('test-lazy-id-map', TestLazyIdMap);
            document.body.append(document.createElement('test-lazy-id-map'));
            return globalThis.idMapProbe + '||' + globalThis.lazyIdMapProbe;
            })()
            "#
        ),
        Ok("true|primary|true|player-container||secondary|player-container|function".to_string())
    );
}

#[test]
fn v8_ytd_app_with_disable_upgrade_stamps_when_attribute_is_removed() {
    let dom = Parser::new("<html><body><ytd-app disable-upgrade='true'></ytd-app></body></html>")
        .parse_document();
    let mut runtime = V8Runtime::new(dom);

    assert_eq!(
        runtime
            .eval_to_string(
                r#"(() => {
                class PolymerBase extends HTMLElement {
                    constructor() {
                        super();
                        this.__dataEnabled = false;
                        this.__dataReady = false;
                        this.readyCount = 0;
                        this.connectedBodyCount = 0;
                        this.$ = {};
                        this._initializeProperties();
                    }
                    _initializeProperties() {}
                    _enableProperties() {
                        if (this.__dataEnabled) return;
                        this.__dataEnabled = true;
                        this.ready();
                    }
                    _attachDom() {
                        const pm = document.createElement('div');
                        pm.id = 'page-manager';
                        this.appendChild(pm);
                        this.$['page-manager'] = pm;
                    }
                    ready() {
                        this.readyCount++;
                        this.__dataReady = true;
                        this._attachDom();
                    }
                    connectedCallback() {
                        this._enableProperties();
                        if (this.$['page-manager']) this.connectedBodyCount++;
                    }
                }
                class YtdApp extends PolymerBase {
                    static get observedAttributes() { return ['disable-upgrade']; }
                    _initializeProperties() {
                        if (this.hasAttribute('disable-upgrade')) {
                            this.__isUpgradeDisabled = true;
                        } else {
                            super._initializeProperties();
                        }
                    }
                    _enableProperties() {
                        if (!this.__isUpgradeDisabled) super._enableProperties();
                    }
                    attributeChangedCallback(name, _oldValue, newValue) {
                        if (name === 'disable-upgrade' && this.__isUpgradeDisabled && newValue === null) {
                            super._initializeProperties();
                            this.__isUpgradeDisabled = false;
                            if (this.isConnected) super.connectedCallback();
                        }
                    }
                    connectedCallback() {
                        if (!this.__isUpgradeDisabled) super.connectedCallback();
                    }
                }
                customElements.define('ytd-app', YtdApp);
                const app = document.querySelector('ytd-app');
                const before = [
                    !!app.__isUpgradeDisabled,
                    app.__dataEnabled,
                    app.readyCount,
                    app.connectedBodyCount,
                    !!app.$['page-manager'],
                ].join(',');
                app.removeAttribute('disable-upgrade');
                const after = [
                    !!app.__isUpgradeDisabled,
                    app.__dataEnabled,
                    app.__dataReady,
                    app.readyCount,
                    app.connectedBodyCount,
                    app.$['page-manager'] ? app.$['page-manager'].id : 'missing',
                ].join(',');
                return before + ' -> ' + after;
            })()"#,
            )
            .unwrap(),
        "true,false,0,0,false -> false,true,true,1,1,page-manager"
    );
}
