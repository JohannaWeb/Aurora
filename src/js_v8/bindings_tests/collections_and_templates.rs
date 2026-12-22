use super::runtime;

#[test]
fn document_collections_list_their_html_elements_in_tree_order() {
    let mut runtime = runtime();
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
        const box = document.createElement('div');
        box.innerHTML = '<img id="i1"><form id="f1"><img id="i2"></form>'
            + '<a id="a1" href="/x"></a><a id="a2"></a><map><area id="r1" href="/y"></map>'
            + '<embed id="e1"><script id="s1"></script>';
        document.body.appendChild(box);
        const ids = c => Array.from(c, el => el.id).filter(Boolean).join(',');
        const before = document.images.length;
        box.appendChild(document.createElement('img'));
        return [ids(document.images), ids(document.forms), ids(document.links),
            ids(document.embeds), ids(document.plugins), ids(document.scripts),
            document.images.length === before + 1,
            Object.getOwnPropertyDescriptor(Document.prototype, 'scripts').get !== undefined,
        ].join('|');
    })()"#
        ),
        Ok("i1,i2|f1|a1,r1|e1|e1|s1|true|true".to_string())
    );
}

#[test]
fn document_all_collection_exposes_same_object_and_live_lookups() {
    let mut runtime = runtime();
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
        const all = document.all;
        const sameObject = document.all === all;
        const distinctFromPrimitives =
            undefined !== all && null !== all && false !== all && '' !== all;
        const toStringTag = Object.prototype.toString.call(all);
        const isInstance = all instanceof HTMLAllCollection;

        let ctorErr = '';
        try { new HTMLAllCollection(); } catch (e) { ctorErr = e.name; }
        let brandErr = '';
        try {
            Object.getOwnPropertyDescriptor(Document.prototype, 'all').get.call({});
        } catch (e) { brandErr = e.name; }
        let lengthBrandErr = '';
        try {
            Object.getOwnPropertyDescriptor(HTMLAllCollection.prototype, 'length').get.call({});
        } catch (e) { lengthBrandErr = e.name; }

        const before = all.length;
        const box = document.createElement('div');
        box.innerHTML = '<div id="single"></div><img name="hero">'
            + '<div name="ignored"></div><span id="dup"></span><a id="dup"></a>';
        document.body.appendChild(box);
        const after = all.length;

        const spreadMatches = [...all].length === after;
        const indexedFirst = all[0] === document.documentElement;
        const itemByIndex = all.item(after - 1).id;
        const itemOob = all.item(after + 5) === null;
        const namedSingle = all.single.id + ',' + all.namedItem('hero').localName;
        const namedIgnored = all.ignored === undefined && all.namedItem('ignored') === null;
        const namedMultiple = all.dup.length + ',' + Array.from(all.item('dup'), e => e.localName).join(':');
        const emptyArg = all.item() === null && all.namedItem('') === null;

        return [
            sameObject, distinctFromPrimitives, toStringTag, isInstance,
            ctorErr, brandErr, lengthBrandErr,
            after - before === 6, spreadMatches, indexedFirst,
            itemByIndex, itemOob, namedSingle, namedIgnored, namedMultiple, emptyArg,
        ].join('|');
    })()"#
        ),
        Ok("true|true|[object HTMLAllCollection]|true|TypeError|TypeError|TypeError|true|true|true|dup|true|single,img|true|2,span:a|true".into())
    );
}

#[test]
fn document_all_is_undetectable_and_callable() {
    let mut runtime = runtime();
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
        const box = document.createElement('div');
        box.innerHTML = '<p id="callme"></p>';
        document.body.appendChild(box);
        const all = document.all;
        return [
            typeof all, !all, all == null, all == undefined, all === undefined,
            all ? 'truthy' : 'falsy', (all ?? 'nullish') === all,
            typeof all.length, all('callme').id, all(0) === document.documentElement,
            all() === null, all('missing') === null,
        ].join('|');
    })()"#
        ),
        Ok("undefined|true|true|true|false|falsy|true|number|callme|true|true|true".into())
    );
}

#[test]
fn template_contents_remain_inert_until_cloned() {
    let mut runtime = runtime();
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
        const log = [];
        class InertChild extends HTMLElement {
            static get observedAttributes() { return ['data-prop']; }
            constructor() {
                super();
                log.push('ctor');
                this.setAttribute('data-upgraded', 'yes');
            }
            connectedCallback() { log.push('connected'); }
            attributeChangedCallback(name, oldV, newV) {
                log.push('attr:' + name + ':' + oldV + '->' + newV);
            }
        }
        customElements.define('inert-child', InertChild);

        const tpl = document.createElement('template');
        tpl.innerHTML = '<inert-child data-prop="[[bound]]"></inert-child>';
        document.body.appendChild(tpl);

        const inside = tpl.content.querySelector('inert-child');
        const beforeClone = [
            log.length,
            tpl.content.parentNode === null,
            inside.isConnected,
            inside.getRootNode() === tpl.content,
            inside.hasAttribute('data-upgraded'),
            inside.getAttribute('data-prop'),
        ].join(',');

        inside.removeAttribute('data-prop');
        const afterAttrRemove = [log.length, inside.hasAttribute('data-prop')].join(',');

        const extracted = document.createDocumentFragment();
        extracted.appendChild(tpl.content);
        const insideExtracted = extracted.querySelector('inert-child');
        insideExtracted.setAttribute('data-prop', 'rebound');
        const afterExtract = [
            log.length,
            insideExtracted.isConnected,
            insideExtracted.hasAttribute('data-upgraded'),
        ].join(',');

        const stamped = document.importNode(extracted, true);
        document.body.appendChild(stamped);
        const live = document.body.querySelector('inert-child');
        const afterStamp = [
            log.join(';'),
            live.isConnected,
            live.getAttribute('data-upgraded'),
            live.getAttribute('data-prop'),
        ].join(',');

        return [beforeClone, afterAttrRemove, afterExtract, afterStamp].join(' | ');
    })()"#
        ),
        Ok("0,true,false,true,false,[[bound]] | 0,false | 0,false,false | ctor;attr:data-prop:null->rebound;connected,true,yes,rebound".into())
    );
}
