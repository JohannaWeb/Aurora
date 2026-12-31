    // Wire the customElements registry (custom_elements.js) to the document:
    // patch createElement for upgrades and prime elements already in the tree.
    if (typeof __aurora.__aurora_init_custom_elements__ === 'function') {
        __aurora.__aurora_init_custom_elements__();
    }
    if (globalThis.customElements && document.documentElement) {
        customElements.upgrade(document.documentElement);
    }

    (function() {
        var targetProto = globalThis.DocumentFragment
            ? DocumentFragment.prototype
            : (globalThis.ShadowRoot ? ShadowRoot.prototype : null);
        if (targetProto && typeof targetProto.Y !== 'function') {
            Object.defineProperty(targetProto, 'Y', {
                value: function() {},
                configurable: true,
                writable: true
            });
        }
    })();
})();
