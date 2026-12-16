//! Document's tree accessors and factories on `Document.prototype`.

use crate::html::Parser;
use crate::js_v8::V8Runtime;

#[test]
fn document_tree_members_are_live_prototype_members() {
    let dom = Parser::new(
        "<html><head><title>  First \n title </title></head><body><p id='p'></p></body></html>",
    )
    .parse_document();
    let mut runtime = V8Runtime::new(dom);
    assert_eq!(
        runtime.eval_to_string(
            r#"(() => {
                const names = ['documentElement', 'body', 'head', 'title', 'defaultView',
                    'getElementById', 'createElement', 'createTextNode', 'createComment',
                    'elementFromPoint', 'addEventListener', 'dispatchEvent'];
                const own = names.filter(n => Object.prototype.hasOwnProperty.call(document, n));
                const before = document.title;
                const p = document.getElementById('p').localName;
                document.title = 'Second';
                const titleText = document.querySelector('title').textContent;
                const oldBody = document.body;
                const body = document.createElement('BODY');
                document.documentElement.replaceChild(body, oldBody);
                return [own.join(), before, document.title, titleText,
                    document.body === body, document.head.localName,
                    document.defaultView === window, p, document.createElement.length,
                    document.createComment('c').nodeType,
                    Object.getOwnPropertyDescriptor(Document.prototype, 'body').get.name].join('|');
            })()"#
        ),
        Ok("|First title|Second|Second|true|head|true|p|1|8|get body".to_string())
    );
}

#[test]
fn setting_title_without_title_element_creates_one_in_head() {
    let dom = Parser::new("<html><head></head><body></body></html>").parse_document();
    let mut runtime = V8Runtime::new(dom);
    assert_eq!(
        runtime.eval_to_string(
            "document.title = 'Made'; [document.title, document.head.firstChild.localName].join('|')"
        ),
        Ok("Made|title".to_string())
    );
}
